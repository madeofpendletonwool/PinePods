// The now-playing socket while the app is in the background: open as long as something plays,
// closed after a while of nothing, and back with the app or with playback.

import 'dart:convert';
import 'dart:io';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

import '../../support/fakes.dart';

class _MockApi extends Mock implements PinepodsService {}

class _MockAudioService extends Mock implements PinepodsAudioService {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late HttpServer server;
  late NowPlayingService service;
  final sockets = <WebSocket>[];
  final received = <Map<String, dynamic>>[];

  setUp(() async {
    HttpOverrides.global = null;
    FlutterSecureStorage.setMockInitialValues({});
    sockets.clear();
    received.clear();
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((request) async {
      final socket = await WebSocketTransformer.upgrade(request);
      sockets.add(socket);
      socket.listen((m) => received.add(jsonDecode(m as String) as Map<String, dynamic>));
    });
    service = NowPlayingService(
      audioPlayerService: MockAudioPlayerService(),
      pinepodsService: _MockApi(),
      pinepodsAudioService: _MockAudioService(),
      idleAfter: const Duration(milliseconds: 200),
    );
    addTearDown(() async {
      service.disconnect();
      await server.close(force: true);
    });
    await service.connect(server: 'http://127.0.0.1:${server.port}', apiKey: 'k', userId: 1);
    await _until(() => service.connected.value && sockets.length == 1);
  });

  void report({required bool playing}) => service.reportNowPlaying(
      episodeId: 5, isYoutube: false, title: 't', artworkUrl: '', positionSec: 9, durationSec: 99,
      playing: playing, speed: 1);

  Future<void> idleTime() => Future<void>.delayed(const Duration(milliseconds: 500));

  test('it closes in the background with nothing playing and returns with the app', () async {
    report(playing: false);
    service.setVisible(false);
    await _until(() => !service.connected.value);
    await _until(() => sockets.first.closeCode != null);
    await idleTime();
    expect(sockets, hasLength(1), reason: 'stays closed');

    received.clear();
    service.setVisible(true);
    await _until(() => sockets.length == 2 && received.isNotEmpty);
    expect(received.first['episode_id'], 5);
  });

  test('it stays open while something plays, and returns when playback starts', () async {
    report(playing: true);
    service.setVisible(false);
    await idleTime();
    expect(service.connected.value, isTrue);

    report(playing: false);
    await _until(() => !service.connected.value);
    received.clear();
    report(playing: true);
    await _until(() => received.isNotEmpty);
    expect(sockets, hasLength(2));
    expect(received.first['playing'], isTrue);
  });

  test('it stays open while the app is on screen', () async {
    report(playing: false);
    await idleTime();
    expect(service.connected.value, isTrue);
    expect(sockets, hasLength(1));
  });
}

Future<void> _until(bool Function() done) async {
  final deadline = DateTime.now().add(const Duration(seconds: 5));
  while (!done()) {
    if (DateTime.now().isAfter(deadline)) fail('timed out');
    await Future<void>.delayed(const Duration(milliseconds: 10));
  }
}
