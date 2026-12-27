// Loopback HTTP servers for network tests. Two servers differ in port, so they are
// different origins.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:connectivity_plus/connectivity_plus.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_http_client.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:shared_preferences/shared_preferences.dart';

class SeenRequest {
  SeenRequest(this.method, this.uri, this.headers, this.body);
  final String method;
  final Uri uri;
  final Map<String, String> headers;
  final String body;
}

class RecordingServer {
  RecordingServer._(this._server, this.handler) {
    address;
    _server.listen((request) async {
      final headers = <String, String>{};
      request.headers.forEach((name, values) => headers[name] = values.join(','));
      final upgrade = WebSocketTransformer.isUpgradeRequest(request);
      final body = upgrade ? '' : await utf8.decodeStream(request);
      requests.add(SeenRequest(request.method, request.uri, headers, body));
      try {
        await handler(request);
        if (!upgrade) await request.response.close();
      } catch (_) {
        // The client went away.
      }
    });
  }

  static Future<RecordingServer> start([FutureOr<void> Function(HttpRequest request)? handler]) async =>
      RecordingServer._(
          await HttpServer.bind(InternetAddress.loopbackIPv4, 0), handler ?? (r) => r.response.write('ok'));

  final HttpServer _server;
  FutureOr<void> Function(HttpRequest request) handler;
  final List<SeenRequest> requests = [];

  late final String address = 'http://127.0.0.1:${_server.port}';
  Future<void> stop() => _server.close(force: true);
}

/// Answers like a PinePods server that knows the share link [key].
FutureOr<void> Function(HttpRequest) pinepods({String key = 'link', String title = 'Episode'}) => (request) {
      final response = request.response;
      if (request.uri.path == '/api/pinepods_check') {
        response.write(jsonEncode({'status_code': 200, 'pinepods_instance': true}));
      } else if (request.uri.path == '/api/data/episode_by_url/$key') {
        response.write(jsonEncode({'episode': linkedEpisode(title: title)}));
      } else if (request.uri.path.startsWith('/api/data/episode_by_url/')) {
        response.statusCode = 404;
      } else {
        response.write('ok');
      }
    };

Map<String, dynamic> linkedEpisode({String title = 'Episode'}) => {
      'podcastname': 'Show',
      'episodetitle': title,
      'episodeurl': 'https://cdn.example/ep.mp3',
      'episodepubdate': '2026-01-01',
    };

ServerProof proofFor(String key) => ServerProof(
    key: key,
    digests: ServerProof.digestsOf(key, linkedEpisode()),
    expires: DateTime.now().add(const Duration(days: 300)));

/// A connection with in-memory storage and a network that never changes by itself.
Future<ServerConnection> testConnection({
  String? server,
  String? alternate,
  AddressChecker checker = checkAddress,
  ServerProof? proof,
  Map<String, Object> prefs = const {},
  List<ConnectivityResult> connectivity = const [ConnectivityResult.wifi],
  Future<Set<String>> Function()? localAddresses,
  DateTime Function() clock = DateTime.now,
}) async {
  FlutterSecureStorage.setMockInitialValues({
    if (proof != null) 'pinepods_server_proof': proof.encode(),
  });
  SharedPreferences.setMockInitialValues({
    'pinepods_server': ?server,
    'pinepods_server_alternate': ?alternate,
    ...prefs,
  });
  final connection = ServerConnection(
    checker: checker,
    connectivity: () async => connectivity,
    localAddresses: localAddresses ?? () async => {'en0|192.168.1.2'},
    clock: clock,
  );
  await connection.start(await SharedPreferences.getInstance());
  return connection;
}

/// Runs [body] the way the app runs, with every HttpClient made by [connection].
Future<T> withConnection<T>(ServerConnection connection, Future<T> Function() body) =>
    HttpOverrides.runWithHttpOverrides(body, ServerHttpOverrides(connection));
