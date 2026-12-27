// The user's plugins, as far as the app shows them: their settings, status and actions.
//
// All of it exists only while an admin has plugins turned on. The rest of the time, and with
// servers that don't have them, nothing is requested. Nothing here polls.
import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';

class PluginException implements Exception {
  /// The plugin, or what was asked of it, isn't there (anymore).
  final bool notFound;
  final bool tooMany;

  /// The server couldn't be reached.
  final bool noConnection;

  /// Settings that weren't accepted: `required`, `invalid`, `out_of_range` or `too_long` by key.
  final Map<String, String> fields;

  const PluginException({this.notFound = false, this.tooMany = false, this.noConnection = false, this.fields = const {}});
}

@immutable
class PluginOutcome {
  final bool ok;

  /// The plugin's own words.
  final String? message;

  /// Why not: `offline`, `timeout` or `refused`; `not_found`, `too_many` and `no_connection`
  /// are the app's own.
  final String? reason;

  const PluginOutcome({required this.ok, this.message, this.reason});
}

class PluginService {
  PluginService._();
  static final PluginService instance = PluginService._();

  static const _staleAfter = Duration(minutes: 5);
  static const _retryAfter = Duration(seconds: 30);

  /// Overridden in tests.
  @visibleForTesting
  DateTime Function() clock = DateTime.now;

  /// The plugins that describe themselves, once asked for.
  final ValueNotifier<List<PluginInterface>> interfaces = ValueNotifier(const []);

  String? _server, _apiKey;

  /// Not before this; null when nothing was asked yet.
  DateTime? _askAgain;

  /// The server doesn't know plugins that describe themselves.
  bool _unsupported = false;
  Future<void>? _loading;

  /// Counts sign-ins, so that an answer for an earlier one is dropped.
  int _session = 0;

  bool get enabled => ServerFeatures.current.value.plugins;

  bool get _signedIn => (_server ?? '').isNotEmpty && (_apiKey ?? '').isNotEmpty;

  /// Use [server] from now on, or nothing with nulls. Asks for nothing yet.
  void signIn(String? server, String? apiKey) {
    final address = server?.trim().replaceAll(RegExp(r'/+$'), '');
    if (address == _server && apiKey == _apiKey) return;
    _server = address;
    _apiKey = apiKey;
    _session++;
    _askAgain = null;
    _unsupported = false;
    _loading = null;
    interfaces.value = const [];
  }

  /// A menu is about to show [interfaces]: get them if they aren't known or are old. Not to be
  /// waited for.
  void ensureFresh() {
    if (!enabled || !_signedIn || _unsupported) return;
    final again = _askAgain;
    if (again != null && clock().isBefore(again)) return;
    unawaited(refresh().catchError((_) {}));
  }

  /// Ask again. What's known stays when that fails.
  Future<void> refresh() {
    if (!enabled) {
      interfaces.value = const [];
      return Future.value();
    }
    return _loading ??= _load();
  }

  Future<void> _load() async {
    final session = _session;
    var next = _retryAfter;
    try {
      final json = await _send('GET', '/interfaces');
      if (session != _session) return;
      next = _staleAfter;
      _unsupported = false;
      interfaces.value = PluginInterface.listFromJson(json['plugins']);
    } on PluginException catch (e) {
      if (!e.notFound) rethrow;
      if (session != _session) return;
      _unsupported = true;
      interfaces.value = const [];
    } finally {
      if (session == _session) {
        _askAgain = clock().add(next);
        _loading = null;
      }
    }
  }

  /// Look whether plugins are still turned on.
  Future<void> checkEnabled() => ServerFeatures.refresh(_server, _apiKey);

  /// Everything the user made, plugins that don't describe themselves included.
  Future<List<PluginEntry>> plugins() async {
    try {
      return PluginEntry.listFromJson((await _send('GET', ''))['plugins']);
    } on PluginException catch (e) {
      if (e.notFound) return const [];
      rethrow;
    }
  }

  Future<void> revoke(int id) async {
    final session = _session;
    try {
      await _send('DELETE', '/$id');
    } on PluginException catch (e) {
      // Revoked somewhere else already.
      if (!e.notFound) rethrow;
    }
    if (session == _session) interfaces.value = [...interfaces.value.where((p) => p.id != id)];
  }

  Future<List<PluginSetting>> settings(int id) async =>
      PluginSetting.listFromJson((await _send('GET', '/$id/settings'))['settings']);

  /// Change only the settings in [values]; null clears one. Returns them all, as stored.
  Future<List<PluginSetting>> saveSettings(int id, Map<String, Object?> values) async =>
      PluginSetting.listFromJson((await _send('PUT', '/$id/settings', {'values': values}))['settings']);

  /// Have the plugin do something. Never throws.
  Future<PluginOutcome> run(int id, PluginAction action, PluginTarget target) async {
    try {
      final json = await _send('POST', '/$id/actions/${Uri.encodeComponent(action.id)}', {'target': target.toJson()});
      final message = json['message'], reason = json['reason'];
      return PluginOutcome(
        ok: json['ok'] == true,
        message: message is String && message.trim().isNotEmpty ? message.trim() : null,
        reason: reason is String ? reason : null,
      );
    } on PluginException catch (e) {
      return PluginOutcome(
        ok: false,
        reason: e.notFound
            ? 'not_found'
            : e.tooMany
                ? 'too_many'
                : e.noConnection
                    ? 'no_connection'
                    : null,
      );
    }
  }

  Future<Map<String, dynamic>> _send(String method, String path, [Map<String, Object?>? body]) async {
    if (!_signedIn) throw const PluginException();
    final request = http.Request(method, Uri.parse('$_server/api/data/plugins$path'))..headers['Api-Key'] = _apiKey!;
    if (body != null) {
      request.headers['Content-Type'] = 'application/json';
      request.body = jsonEncode(body);
    }
    final http.Response response;
    Object? json;
    try {
      // The server gives a plugin 20 seconds to answer.
      response = await request.send().then(http.Response.fromStream).timeout(const Duration(seconds: 30));
    } catch (_) {
      throw const PluginException(noConnection: true);
    }
    try {
      json = jsonDecode(utf8.decode(response.bodyBytes));
    } on FormatException {
      json = null;
    }
    if (response.statusCode == 200 && json is Map<String, dynamic>) return json;
    final fields = json is Map && json['error'] == 'invalid_settings' ? json['fields'] : null;
    throw PluginException(
      notFound: response.statusCode == 404 || response.statusCode == 405,
      tooMany: response.statusCode == 429,
      fields: {
        if (fields is Map)
          for (final MapEntry(:key, :value) in fields.entries) '$key': '$value',
      },
    );
  }
}
