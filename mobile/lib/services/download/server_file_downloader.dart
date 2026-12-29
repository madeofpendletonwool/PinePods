import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:logging/logging.dart';
import 'package:path/path.dart' show join;
import 'package:pinepods_mobile/core/environment.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Downloads episodes from the user's own server when that takes custom headers or
/// may move between addresses.
///
/// The system downloader can do neither safely: it stores headers unencrypted, repeats
/// them to redirect targets, and is tied to one address. The price is that these
/// downloads only run while the app does; they carry on where they were afterwards.
class ServerFileDownloader {
  ServerFileDownloader(this._onProgress, {
    HttpClient Function() createClient = HttpClient.new,
    Duration Function(int attempt)? retryDelay,
  })  : _client = createClient(),
        _retryDelay = retryDelay ?? ((attempt) => Duration(seconds: (attempt * attempt).clamp(1, 60)));

  /// Marks task ids as belonging here rather than to the system downloader.
  static const idPrefix = 'server-';

  static const _pendingKey = 'pinepods_server_downloads';
  static const _maxRunning = 2;

  /// Tries without a single byte before a download counts as failed.
  static const _maxAttempts = 8;
  static const _stalled = Duration(seconds: 60);

  final _log = Logger('ServerFileDownloader');
  final void Function(DownloadProgress progress) _onProgress;
  final HttpClient _client;
  final Duration Function(int attempt) _retryDelay;
  final List<_Task> _tasks = [];
  int _running = 0;

  /// Carry on with downloads the app was closed during.
  Future<void> resume() async {
    final prefs = await SharedPreferences.getInstance();
    try {
      for (final item in jsonDecode(prefs.getString(_pendingKey) ?? '[]') as List) {
        final id = item['id'] as String;
        if (_tasks.any((t) => t.id == id)) continue;
        _tasks.add(_Task(id, Uri.parse(item['url'] as String), item['path'] as String));
      }
    } catch (e) {
      _log.warning('Could not read unfinished downloads: ${e.runtimeType}');
    }
    _pump();
  }

  Future<String> enqueue(String url, String directory, String fileName) async {
    final id = '$idPrefix${DateTime.now().microsecondsSinceEpoch}';
    final task = _Task(id, _withoutKey(Uri.parse(url)), join(directory, fileName));
    _tasks.add(task);
    await _save();
    // The caller stores the id first, so progress can be matched to the episode.
    Timer(const Duration(milliseconds: 500), _pump);
    return id;
  }

  Set<String> get running => {for (final t in _tasks) t.id};

  Future<void> cancel(String id, {bool keepPartial = false}) async {
    final task = _tasks.where((t) => t.id == id).firstOrNull;
    if (task == null) return;
    task.cancelled = true;
    task.keepPartial = keepPartial;
    task.request?.abort();
    _tasks.remove(task);
    await _save();
    if (!task.running && !keepPartial) await _delete(task.partial);
    _onProgress(DownloadProgress(id, 0, DownloadState.cancelled));
  }

  void _pump() {
    for (final task in _tasks.where((t) => !t.running).toList()) {
      if (_running >= _maxRunning) return;
      _running++;
      task.running = true;
      unawaited(_run(task).whenComplete(() {
        _running--;
        _pump();
      }));
    }
  }

  Future<void> _run(_Task task) async {
    var attempt = 0;
    var done = false;
    int? refusal;
    while (!task.cancelled) {
      final before = await _lengthOf(task.partial);
      try {
        await _transfer(task);
        done = true;
        break;
      } on _Refused catch (e) {
        _log.warning('Download refused: HTTP ${e.status}');
        refusal = e.status;
        break;
      } catch (e) {
        if (task.cancelled) break;
        attempt = await _lengthOf(task.partial) > before ? 1 : attempt + 1;
        _log.info('Download interrupted (${e.runtimeType}), attempt $attempt');
        if (attempt >= _maxAttempts) break;
        await Future<void>.delayed(_retryDelay(attempt));
      }
    }
    if (task.cancelled) {
      if (!task.keepPartial) await _delete(task.partial);
      return;
    }
    if (!done) await _delete(task.partial);
    _tasks.remove(task);
    await _save();
    _onProgress(DownloadProgress(task.id, done ? 100 : 0, done ? DownloadState.downloaded : DownloadState.failed,
        httpStatus: refusal));
  }

  Future<void> _transfer(_Task task) async {
    final have = await _lengthOf(task.partial);
    final request = await _client.getUrl(await _withKey(task.url));
    task.request = request;
    if (task.cancelled) request.abort();
    request.headers
      ..set(HttpHeaders.userAgentHeader, Environment.userAgent())
      ..set(HttpHeaders.acceptEncodingHeader, 'identity');
    if (have > 0) request.headers.set(HttpHeaders.rangeHeader, 'bytes=$have-');
    final response = await request.close().timeout(_stalled);

    if (response.statusCode == HttpStatus.requestedRangeNotSatisfiable && have > 0) {
      await response.drain<void>();
      await _delete(task.partial);
      throw const HttpException('Starting over');
    }
    if (response.statusCode != 200 && response.statusCode != 206) {
      await response.drain<void>();
      if (response.statusCode >= 500 || response.statusCode == 429) throw HttpException('HTTP ${response.statusCode}');
      throw _Refused(response.statusCode);
    }
    // A sign-in page from an access proxy is not an episode.
    if (response.headers.contentType?.mimeType == 'text/html') {
      await response.drain<void>();
      throw _Refused(response.statusCode);
    }

    final resumed = response.statusCode == 206 && have > 0;
    var received = resumed ? have : 0;
    final total = response.contentLength < 0 ? -1 : received + response.contentLength;
    final sink = File(task.partial).openWrite(mode: resumed ? FileMode.append : FileMode.write);
    var reported = -1;
    var reportedAt = DateTime(0);
    try {
      await sink.addStream(response.timeout(_stalled).map((chunk) {
        received += chunk.length;
        final percent = total > 0 ? (received * 100 ~/ total).clamp(0, 99) : 0;
        final now = DateTime.now();
        if (percent != reported && !task.cancelled && now.difference(reportedAt) > const Duration(seconds: 1)) {
          reported = percent;
          reportedAt = now;
          _onProgress(DownloadProgress(task.id, percent, DownloadState.downloading,
              receivedBytes: received, totalBytes: total > 0 ? total : null));
        }
        return chunk;
      }));
    } finally {
      await sink.close();
    }
    if (task.cancelled) return;
    if (total >= 0 && received < total) throw const HttpException('The connection closed early');
    await File(task.partial).rename(task.path);
  }

  /// The API key stays out of the saved list; it is added when a request is made.
  static Uri _withoutKey(Uri url) =>
      url.queryParameters.containsKey('api_key') ? _setKey(url, '') : url;

  static Future<Uri> _withKey(Uri url) async {
    if (!url.queryParameters.containsKey('api_key')) return url;
    final prefs = await SharedPreferences.getInstance();
    return _setKey(url, prefs.getString('pinepods_api_key') ?? '');
  }

  static Uri _setKey(Uri url, String key) => url.replace(queryParameters: {...url.queryParameters, 'api_key': key});

  Future<void> _save() async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(
        _pendingKey, jsonEncode([for (final t in _tasks) {'id': t.id, 'url': t.url.toString(), 'path': t.path}]));
  }

  static String partialOf(String path) => '$path.part';

  static Future<int> _lengthOf(String path) async {
    final file = File(path);
    return await file.exists() ? await file.length() : 0;
  }

  static Future<void> _delete(String path) async {
    try {
      await File(path).delete();
    } on FileSystemException {
      // Never started, or already gone.
    }
  }
}

class _Task {
  _Task(this.id, this.url, this.path);

  final String id;
  final Uri url;
  final String path;
  bool running = false;
  bool cancelled = false;
  bool keepPartial = false;
  HttpClientRequest? request;

  String get partial => ServerFileDownloader.partialOf(path);
}

class _Refused implements Exception {
  const _Refused(this.status);
  final int status;
}
