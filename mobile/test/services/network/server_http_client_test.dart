// Every request in the app goes through these clients, so this is where the rule that
// custom headers only ever reach the user's own server is checked.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:extended_image/extended_image.dart' show ExtendedNetworkImageProvider;
import 'package:flutter/painting.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:podcast_search/podcast_search.dart';
import 'package:web_socket_channel/io.dart';

import '../../support/http_servers.dart';

const _secret = 'hunter2';
const _name = 'cf-access-client-secret';

final _png = base64Decode(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgZGL+DwABFAEG1rmmRQAAAABJRU5ErkJggg==');

const _feed = '<?xml version="1.0"?><rss version="2.0"><channel><title>t</title><description>d</description>'
    '<link>https://e.example</link></channel></rss>';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late RecordingServer server;
  late RecordingServer other;
  late ServerConnection connection;

  Future<void> redirectTo(HttpRequest request, String location) =>
      request.response.redirect(Uri.parse(location), status: 302);

  setUp(() async {
    server = await RecordingServer.start();
    other = await RecordingServer.start();
    connection = await testConnection(server: server.address);
    await connection.setHeaders(const [ServerHeader('CF-Access-Client-Secret', _secret)]);
  });

  tearDown(() async {
    connection.dispose();
    await server.stop();
    await other.stop();
  });

  void expectNoSecret(RecordingServer s) {
    expect(s.requests, isNotEmpty);
    for (final r in s.requests) {
      expect(r.headers.keys, isNot(contains(_name)));
      expect('${r.headers} ${r.uri} ${r.body}', isNot(contains(_secret)));
    }
  }

  test('requests to the server carry the headers next to the app\'s own', () async {
    await withConnection(connection, () async {
      await http.get(Uri.parse('${server.address}/api/x'), headers: {'Api-Key': 'k'});
      await http.post(Uri.parse('${server.address}/api/y'), body: 'hello');
    });
    expect(server.requests.map((r) => r.headers[_name]), [_secret, _secret]);
    expect(server.requests.first.headers['api-key'], 'k');
    expect(server.requests.last.body, 'hello');
  });

  test('other hosts, ports and lookalikes never get them', () async {
    await withConnection(connection, () => http.get(Uri.parse('${other.address}/ep.mp3')));
    expectNoSecret(other);

    final named = await testConnection(server: 'https://pods.example.com/app');
    expect(named.isServerAddress('https://pods.example.com/app/api'), isTrue);
    expect(named.isServerAddress('wss://pods.example.com/app/ws'), isTrue);
    for (final url in [
      'https://pods.example.com/application',
      'http://pods.example.com/app/x',
      'https://pods.example.com:8443/app/x',
      'https://pods.example.com.evil.net/app/x',
      'https://pods.example.com@evil.net/app/x',
      'https://cdn.pods.example.com/app/x',
    ]) {
      expect(named.isServerAddress(url), isFalse, reason: url);
    }
    named.dispose();
  });

  test('a redirect to another origin gets neither the headers nor the API key', () async {
    server.handler = (r) => redirectTo(r, '${other.address}/art.jpg');
    final body = await withConnection(
        connection, () async => (await http.get(Uri.parse('${server.address}/a'), headers: {'Api-Key': 'k', 'X-Mine': '1'})).body);
    expect(body, 'ok');
    expect(server.requests.single.headers[_name], _secret);
    expectNoSecret(other);
    expect(other.requests.single.headers.keys, isNot(contains('api-key')));
    expect(other.requests.single.headers['x-mine'], '1');
  });

  test('a redirect within the server keeps them, and one that bounces back does not regain them', () async {
    server.handler = (r) => r.uri.path == '/a' ? redirectTo(r, '/b') : r.response.write('b');
    await withConnection(connection, () => http.get(Uri.parse('${server.address}/a')));
    expect(server.requests.map((r) => r.headers[_name]), [_secret, _secret]);

    server.requests.clear();
    server.handler = (r) => r.uri.path == '/a' ? redirectTo(r, '${other.address}/hop') : r.response.write('b');
    other.handler = (r) => redirectTo(r, '${server.address}/b');
    await withConnection(connection, () => http.get(Uri.parse('${server.address}/a')));
    expectNoSecret(other);
    expect(server.requests.last.headers.keys, isNot(contains(_name)));
  });

  test('callers that turn redirects off still see them', () async {
    server.handler = (r) => redirectTo(r, '${other.address}/x');
    await withConnection(connection, () async {
      final response = await (http.Request('GET', Uri.parse('${server.address}/a'))..followRedirects = false).send();
      expect(response.statusCode, 302);
    });
    expect(other.requests, isEmpty);
  });

  test('loading a feed with podcast_search does not switch the headers off or leak them', () async {
    other.handler = (r) => r.response.write(_feed);
    await withConnection(connection, () async {
      await Feed.loadFeed(url: '${other.address}/feed.xml');
      await http.get(Uri.parse('${server.address}/api/x'));
    });
    expectNoSecret(other);
    expect(server.requests.single.headers[_name], _secret);
    HttpOverrides.global = null;
  });

  test('images from the server get them, artwork elsewhere does not', () async {
    for (final s in [server, other]) {
      s.handler = (r) => r.response.add(_png);
    }
    await withConnection(connection, () async {
      for (final s in [server, other]) {
        final done = Completer<void>();
        ExtendedNetworkImageProvider('${s.address}/art.png', cache: false).resolve(ImageConfiguration.empty).addListener(
            ImageStreamListener((_, _) => done.complete(), onError: (e, _) => done.completeError(e)));
        await done.future;
      }
    });
    expect(server.requests.single.headers[_name], _secret);
    expectNoSecret(other);
  });

  test('the websocket handshake carries them', () async {
    server.handler = (r) async => (await WebSocketTransformer.upgrade(r)).add('hi');
    await withConnection(connection, () async {
      // The default client already exists here, made by the test runner's own socket.
      final channel = IOWebSocketChannel.connect(Uri.parse('${server.address.replaceFirst('http', 'ws')}/ws'),
          customClient: HttpClient());
      expect(await channel.stream.first, 'hi');
      await channel.sink.close();
    });
    expect(server.requests.single.headers[_name], _secret);
  });

  test('neither values nor the API key end up in the log', () async {
    final lines = <String>[];
    Logger.root.level = Level.ALL;
    final sub = Logger.root.onRecord.listen((r) => lines.add('$r ${r.error}'));
    await server.stop();
    await withConnection(connection, () async {
      await expectLater(http.get(Uri.parse('${server.address}/x'), headers: {'Api-Key': 'k3y'}), throwsA(anything));
    });
    await connection.setHeaders(const [ServerHeader('X-Other', _secret)]);
    await sub.cancel();
    expect(lines.join('\n'), isNot(contains(_secret)));
    expect(lines.join('\n'), isNot(contains('k3y')));
  });

  group('with two addresses', () {
    late RecordingServer second;

    setUp(() async {
      server.handler = pinepods();
      second = await RecordingServer.start(pinepods());
      connection.dispose();
      connection = await testConnection(server: server.address, alternate: second.address, proof: proofFor('link'));
      await connection.setHeaders(const [ServerHeader('CF-Access-Client-Secret', _secret)]);
      await connection.recheck();
      server.requests.clear();
      second.requests.clear();
    });

    tearDown(() => second.stop());

    test('a request moves to the other address when the first stops answering', () async {
      await server.stop();
      final body = await withConnection(
          connection, () async => (await http.get(Uri.parse('${server.address}/api/x?a=%2B'), headers: {'Api-Key': 'k'})).body);
      expect(body, 'ok');
      final moved = second.requests.last;
      expect('${moved.uri}', '/api/x?a=%2B');
      expect(moved.headers['api-key'], 'k');
      expect(moved.headers[_name], _secret);
      expect(connection.server, server.address, reason: 'the stored address stays the same');
    });

    test('a write sent to a dead address is repeated on the live one with its body', () async {
      await server.stop();
      await withConnection(connection, () => http.post(Uri.parse('${server.address}/api/y'), body: 'hello'));
      expect(second.requests.where((r) => r.method == 'POST').single.body, 'hello');
    });

    test('nothing is sent to an address that turns out to be someone else\'s server', () async {
      await server.stop();
      second.handler = pinepods(key: 'theirs');
      await withConnection(connection, () async {
        await expectLater(
            http.get(Uri.parse('${server.address}/api/x'), headers: {'Api-Key': 'k'}), throwsA(isA<http.ClientException>()));
      });
      for (final r in second.requests) {
        expect(r.uri.path, anyOf('/api/pinepods_check', '/api/data/episode_by_url/link'));
        expect(r.headers.keys, isNot(anyOf(contains('api-key'), contains(_name))));
      }
      expect(connection.results[second.address], AddressCheck.differentServer);
    });
  });
}
