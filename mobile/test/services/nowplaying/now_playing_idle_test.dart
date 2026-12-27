// The now-playing socket while the app is in the background: open as long as something plays,
// closed after a while of nothing, and back with the app or with playback.

import 'dart:convert';
import 'dart:io';

import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_secure_storage/test/test_flutter_secure_storage_platform.dart';
// ignore: depend_on_referenced_packages
import 'package:flutter_secure_storage_platform_interface/flutter_secure_storage_platform_interface.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

import '../../support/factories.dart';
import '../../support/fakes.dart';

class _MockApi extends Mock implements PinepodsService {}

class _MockAudioService extends Mock implements PinepodsAudioService {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late HttpServer server;
  late NowPlayingService service;
  late MockAudioPlayerService audio;
  final sockets = <WebSocket>[];
  final received = <Map<String, dynamic>>[];
  final ids = <String?>[];

  setUp(() async {
    HttpOverrides.global = null;
    FlutterSecureStorage.setMockInitialValues({});
    sockets.clear();
    received.clear();
    ids.clear();
    server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    server.listen((request) async {
      ids.add(request.uri.queryParameters['device_id']);
      final socket = await WebSocketTransformer.upgrade(request);
      sockets.add(socket);
      socket.listen((m) => received.add(jsonDecode(m as String) as Map<String, dynamic>));
    });
    audio = MockAudioPlayerService();
    service = NowPlayingService(
      audioPlayerService: audio,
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

  test('overlapping first connects agree on one device id', () async {
    service.disconnect();
    FlutterSecureStoragePlatform.instance = _SlowFirstWrite();
    ids.clear();
    final fresh = NowPlayingService(
      audioPlayerService: MockAudioPlayerService(),
      pinepodsService: _MockApi(),
      pinepodsAudioService: _MockAudioService(),
    );
    addTearDown(fresh.disconnect);
    Future<void> connect() => fresh.connect(server: 'http://127.0.0.1:${server.port}', apiKey: 'k', userId: 1);
    await Future.wait([connect(), connect()]);
    await _until(() => ids.isNotEmpty);
    expect(ids, [fresh.selfDeviceId]);
  });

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

  test('a time in an episode a speaker has goes to the speaker', () async {
    Map<String, dynamic> device(String id, String type, {int episode = 0}) =>
        {'device_id': id, 'device_name': id, 'device_type': type, 'episode_id': episode, 'is_youtube': false};
    sockets.first.add(jsonEncode({
      'type': 'devices',
      'devices': [device('web', 'Web', episode: 7), device('cast:1', 'Speaker', episode: 5), device('cast:2', 'TV')],
    }));
    await _until(() => service.devices.value.length == 3);
    received.clear();
    expect(service.speakerPlaysFrom(7, false, 90), isFalse, reason: 'another app, not a speaker');
    expect(service.speakerPlaysFrom(5, true, 90), isFalse, reason: 'a video with the same number');
    expect(service.speakerPlaysFrom(5, false, 90), isTrue);
    await _until(() => received.length == 2);
    expect(received.map((c) => (c['target_device_id'], c['action'])), [('cast:1', 'seek'), ('cast:1', 'play')]);
    expect(received.first['args']['position_sec'], 90);
  });

  test('what is sent to a speaker is stopped here, what is sent to an app is paused', () async {
    when(() => audio.nowPlaying).thenReturn(buildEpisode());
    when(() => audio.stop()).thenAnswer((_) async {});
    when(() => audio.pause()).thenAnswer((_) async {});
    report(playing: true);
    sockets.first.add(jsonEncode({
      'type': 'devices',
      'devices': [
        {'device_id': 'web', 'device_type': 'Web'},
        {'device_id': 'cast:1', 'device_type': 'Speaker'},
      ],
    }));
    await _until(() => service.devices.value.length == 2);
    Future<void> send(String target) async {
      received.clear();
      final outcome = service.sendPlaybackTo(target)!;
      await _until(() => received.any((m) => m['type'] == 'command'));
      final id = received.firstWhere((m) => m['type'] == 'command')['cmd_id'];
      sockets.first.add(jsonEncode({'type': 'ack', 'ok': true, 'cmd_id': id, 'target_device_id': target}));
      expect(await outcome, isNull);
    }

    await send('web');
    verify(() => audio.pause()).called(1);
    verifyNever(() => audio.stop());
    await send('cast:1');
    verify(() => audio.stop()).called(1);
  });

  test('a speaker that has the episode after all ends it here and takes the error back', () async {
    when(() => audio.nowPlaying).thenReturn(buildEpisode());
    when(() => audio.stop()).thenAnswer((_) async {});
    report(playing: true);
    Future<void> list(int episode) async {
      final before = service.devices.value;
      sockets.last.add(jsonEncode({
        'type': 'devices',
        'devices': [
          {'device_id': 'cast:1', 'device_type': 'Speaker', 'episode_id': episode, 'playing': true},
        ],
      }));
      await _until(() => !identical(service.devices.value, before));
    }

    Future<String> send() async {
      received.clear();
      service.sendPlaybackTo('cast:1');
      await _until(() => received.any((m) => m['type'] == 'command'));
      return received.firstWhere((m) => m['type'] == 'command')['cmd_id'] as String;
    }

    await list(0);
    final id = await send();
    sockets.last.add(jsonEncode({'type': 'ack', 'ok': false, 'reason': 'offline', 'cmd_id': id, 'target_device_id': 'cast:1'}));
    await _until(() => service.lastCommandError.value != null);
    await list(6);
    verifyNever(() => audio.stop());
    await list(5);
    verify(() => audio.stop()).called(1);
    expect(service.lastCommandError.value, isNull);

    // The connection drops before the answer.
    await list(0);
    await send();
    await list(5);
    verifyNever(() => audio.stop());
    service.setVisible(false);
    report(playing: false);
    await _until(() => !service.connected.value);
    service.setVisible(true);
    await _until(() => sockets.length == 2 && service.connected.value);
    await list(5);
    verify(() => audio.stop()).called(1);
  });

  test("a device's own control is a command, and its refusal is said", () async {
    sockets.first.add(jsonEncode({
      'type': 'devices',
      'devices': [
        {'device_id': 'plugin:3:a', 'device_name': 'Kitchen', 'device_type': 'Speaker'},
      ],
    }));
    await _until(() => service.devices.value.isNotEmpty);
    final device = service.devices.value.single;
    final outcome = service.setControl(device, 'bass', 4);
    await _until(() => received.any((m) => m['action'] == 'control'));
    final command = received.last;
    expect(command['target_device_id'], 'plugin:3:a');
    expect(command['args'], {'id': 'bass', 'value': 4});
    sockets.first.add(jsonEncode(
        {'type': 'ack', 'ok': false, 'reason': 'failed', 'cmd_id': command['cmd_id'], 'target_device_id': 'plugin:3:a'}));
    expect(await outcome, "Kitchen didn't do that.");
    expect(service.lastCommandError.value, "Kitchen didn't do that.");

    service.disconnect();
    expect(await service.setControl(device, 'bass', 5), isNotNull, reason: 'it was not sent');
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

/// Saves the first value after the second.
class _SlowFirstWrite extends TestFlutterSecureStoragePlatform {
  _SlowFirstWrite() : super({});

  var _writes = 0;

  @override
  Future<void> write({required String key, required String value, required Map<String, String> options}) async {
    if (_writes++ == 0) await Future<void>.delayed(const Duration(milliseconds: 100));
    await super.write(key: key, value: value, options: options);
  }
}
