import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/server_file_downloader.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../support/http_servers.dart';

final _file = List.generate(200000, (i) => i % 251);

/// Serves [_file] with ranges; the first [breaks] answers stop half way.
void Function(HttpRequest) _serve({int breaks = 0}) {
  var left = breaks;
  return (request) async {
    final range = request.headers.value('range');
    final from = range == null ? 0 : int.parse(RegExp(r'bytes=(\d+)-').firstMatch(range)!.group(1)!);
    final body = _file.sublist(from);
    final response = request.response
      ..statusCode = from == 0 ? 200 : 206
      ..contentLength = body.length;
    if (left-- > 0) {
      final socket = await response.detachSocket();
      socket.add(body.sublist(0, 50000));
      await socket.flush();
      socket.destroy();
      return;
    }
    response.add(body);
  };
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Directory dir;
  late RecordingServer server;
  late List<DownloadProgress> progress;

  setUp(() async {
    dir = await Directory.systemTemp.createTemp('downloads');
    server = await RecordingServer.start(_serve());
    progress = [];
    SharedPreferences.setMockInitialValues({'pinepods_api_key': 'k3y'});
  });

  tearDown(() async {
    await server.stop();
    await dir.delete(recursive: true);
  });

  ServerFileDownloader downloader({HttpClient Function() createClient = HttpClient.new}) =>
      ServerFileDownloader(progress.add, createClient: createClient, retryDelay: (_) => const Duration(milliseconds: 10));

  Future<void> finished(String id) async {
    for (var i = 0; i < 500; i++) {
      if (progress.any((p) => p.id == id && p.status != DownloadState.downloading)) return;
      await Future<void>.delayed(const Duration(milliseconds: 20));
    }
    fail('The download never finished');
  }

  String url(String address) => '$address/api/data/stream/5?api_key=k3y&user_id=1&type=episode';
  File file() => File('${dir.path}/ep.mp3');

  Future<T> real<T>(Future<T> Function() body) => HttpOverrides.runWithHttpOverrides(body, _Real());

  test('an interrupted download carries on from where it was', () => real(() async {
        server.handler = _serve(breaks: 2);
        final id = await downloader().enqueue(url(server.address), dir.path, 'ep.mp3');
        await finished(id);
        expect(progress.last.status, DownloadState.downloaded);
        expect(await file().readAsBytes(), _file);
        expect(server.requests.map((r) => r.headers['range']), [null, 'bytes=50000-', 'bytes=100000-']);
        expect(server.requests.every((r) => r.uri.queryParameters['api_key'] == 'k3y'), isTrue);
      }));

  test('the saved list has no API key, and a new launch finishes it', () => real(() async {
        final first = downloader();
        final id = await first.enqueue(url(server.address), dir.path, 'ep.mp3');
        final prefs = await SharedPreferences.getInstance();
        expect(prefs.getString('pinepods_server_downloads'), allOf(contains(id), isNot(contains('k3y'))));

        final next = downloader();
        await next.resume();
        await first.cancel(id);
        progress.removeWhere((p) => p.status == DownloadState.cancelled);
        await finished(id);
        expect(await file().readAsBytes(), _file);
        expect(prefs.getString('pinepods_server_downloads'), '[]');
      }));

  test('a sign-in page or a refusal is a failed download, not an episode', () => real(() async {
        server.handler = (r) => r.response
          ..headers.contentType = ContentType.html
          ..write('<html>');
        final id = await downloader().enqueue(url(server.address), dir.path, 'ep.mp3');
        await finished(id);
        expect(progress.last.status, DownloadState.failed);
        expect(dir.listSync(), isEmpty);
      }));

  test('cancelling removes what was there', () => real(() async {
        final d = downloader();
        final id = await d.enqueue(url(server.address), dir.path, 'ep.mp3');
        await d.cancel(id);
        await Future<void>.delayed(const Duration(milliseconds: 700));
        expect(progress.single.status, DownloadState.cancelled);
        expect(server.requests, isEmpty);
        expect(dir.listSync(), isEmpty);
      }));

  test('it moves to the other address mid-file, with the headers', () async {
    final second = await RecordingServer.start((r) => r.uri.path.startsWith('/api/data/stream') ? _serve()(r) : pinepods()(r));
    final partial = File('${dir.path}/ep.mp3.part');
    server.handler = (r) async {
      if (!r.uri.path.startsWith('/api/data/stream')) return pinepods()(r);
      r.response.contentLength = _file.length;
      final socket = await r.response.detachSocket();
      socket.add(_file.sublist(0, 50000));
      await socket.flush();
      // The address goes away only once the first half is saved.
      while (!partial.existsSync() || partial.lengthSync() < 50000) {
        await Future<void>.delayed(const Duration(milliseconds: 5));
      }
      await server.stop();
      socket.destroy();
    };
    final connection =
        await testConnection(server: server.address, alternate: second.address, proof: proofFor('link'), prefs: {'pinepods_api_key': 'k3y'});
    await connection.setHeaders(const [ServerHeader('X-Auth', 'v')]);
    await connection.recheck();

    await withConnection(connection, () async {
      final id = await downloader().enqueue(url(server.address), dir.path, 'ep.mp3');
      await finished(id);
    });
    expect(progress.last.status, DownloadState.downloaded);
    expect(await file().readAsBytes(), _file);
    final resumed = second.requests.where((r) => r.headers.containsKey('range')).single;
    expect(resumed.headers['range'], 'bytes=50000-');
    expect(resumed.headers['x-auth'], 'v');
    connection.dispose();
    await second.stop();
  });
}

class _Real extends HttpOverrides {}
