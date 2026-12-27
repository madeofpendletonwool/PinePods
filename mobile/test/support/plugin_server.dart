// A PinePods server with one plugin that describes itself, for tests with a mocked HTTP client.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';

const allSettings = <Map<String, Object?>>[
  {
    'key': 'url', 'type': 'text', 'label': 'Server address', 'help': 'Where Music Assistant runs.',
    'placeholder': 'http://192.168.1.5:8095', 'required': true, 'value': 'http://10.0.0.5:8095',
  },
  {'key': 'token', 'type': 'secret', 'label': 'Access token', 'required': true, 'is_set': true},
  {'key': 'pin', 'type': 'secret', 'label': 'Speaker PIN', 'is_set': true},
  {'key': 'volume', 'type': 'number', 'label': 'Start volume', 'min': 0, 'max': 100, 'step': 5, 'default': 30, 'value': 30},
  {'key': 'announce', 'type': 'toggle', 'label': 'Announce episodes', 'help': 'Say the title first.', 'value': false},
  {
    'key': 'quality', 'type': 'select', 'label': 'Quality', 'default': 'high', 'value': 'high',
    'options': [
      {'value': 'high', 'label': 'High'},
      {'value': 'low', 'label': 'Low'},
    ],
  },
  {'key': 'when', 'type': 'calendar', 'label': 'From the future'},
];

const musicAssistant = <String, Object?>{
  'id': 3,
  'name': 'Music Assistant',
  'description': 'Plays on Music Assistant speakers',
  'connected': true,
  'status': {'state': 'ok', 'text': 'Connected, 6 speakers'},
  'has_settings': true,
  'actions': [
    {'id': 'test', 'label': 'Test connection', 'icon': 'check', 'places': ['settings'], 'confirm': null},
    {'id': 'send', 'label': 'Send to kitchen', 'icon': 'speaker', 'places': ['episode', 'podcast'], 'confirm': null},
    {'id': 'all', 'label': 'Play everywhere', 'icon': 'rocket', 'places': ['episode', 'watch'], 'confirm': "Stop what's playing?"},
  ],
};

const _entry = <String, Object?>{
  'id': 3, 'name': 'Music Assistant', 'scopes': ['devices', 'interface'], 'last_seen': '2026-12-26T10:00:00Z', 'has_interface': true,
};

class PluginServer {
  bool enabled = true;

  /// From before plugins.
  bool old = false;
  List<Object?> interfaces = [musicAssistant];
  List<Object?> entries = [_entry];
  List<Map<String, Object?>> settings = [...allSettings];
  (int, Object) saved = (200, const {});
  (int, Object) outcome = (200, const {'ok': true, 'message': 'Playing in the kitchen'});

  final requests = <http.Request>[];

  Iterable<http.Request> to(String path, [String method = 'GET']) =>
      requests.where((r) => r.url.path == '/api/data$path' && r.method == method);

  Future<http.Response> handle(http.Request request) async {
    requests.add(request);
    http.Response reply(int status, Object body) =>
        http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json; charset=utf-8'});
    final path = request.url.path.replaceFirst('/api/data', '');
    if (path == '/config') return reply(200, {if (!old) 'plugins_enabled': enabled});
    if (old) return http.Response('', 404);
    switch ((request.method, path)) {
      case ('GET', '/plugins/interfaces'):
        return reply(200, {'plugins': enabled ? interfaces : const []});
      case ('GET', '/plugins'):
        return reply(200, {'plugins': entries, 'limit': 20});
      case ('GET', '/plugins/3/settings'):
        return reply(200, {'settings': settings});
      case ('PUT', '/plugins/3/settings'):
        return saved.$1 == 200 ? reply(200, {'settings': settings}) : reply(saved.$1, saved.$2);
      case ('DELETE', '/plugins/3'):
        return reply(200, {'success': true});
      case ('POST', _) when path.startsWith('/plugins/3/actions/'):
        return reply(outcome.$1, outcome.$2);
    }
    return http.Response('', 404);
  }

  /// Run [body] signed in to this server, as the app is after it started.
  Future<void> use(Future<void> Function() body) => http.runWithClient(() async {
        PluginService.instance
          ..signIn(null, null)
          ..clock = DateTime.now
          ..signIn('https://pods.test/', 'key');
        await ServerFeatures.refresh('https://pods.test', 'key');
        requests.clear();
        await body();
        ServerFeatures.current.value = const ServerFeatures();
      }, () => MockClient(handle));
}

void testPlugins(String name, Future<void> Function(WidgetTester tester, PluginServer server) body) =>
    testWidgets(name, (tester) async {
      final server = PluginServer();
      await server.use(() => body(tester, server));
    });
