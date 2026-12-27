// Recovery behaviour of NativeAudioPlayerService once the native player has
// failed: the UI must land in (and stay in) the error state, and play() must
// reload the episode rather than resume an item native can no longer play.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/factories.dart';
import '../../support/http_servers.dart';
import '../../support/in_memory_repository.dart';

/// Skip ranges only reach native on a phone, so note what is asked for here.
class _RecordingPlayer extends NativeAudioPlayerService {
  _RecordingPlayer({required super.repository, required super.settingsService});

  final adRanges = <List<Map<String, double>>>[];

  @override
  Future<void> applyEpisodeSkipSegments({
    required bool silenceEnabled,
    required List<Map<String, double>> silenceRanges,
    required List<Map<String, double>> adRanges,
  }) {
    this.adRanges.add(adRanges);
    return super.applyEpisodeSkipSegments(
        silenceEnabled: silenceEnabled, silenceRanges: silenceRanges, adRanges: adRanges);
  }
}

class _MockSettings extends Mock implements SettingsService {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  late List<String> calls;
  late StreamController<Object?> nativeEvents;
  late _RecordingPlayer service;

  setUp(() async {
    calls = [];
    nativeEvents = StreamController<Object?>.broadcast();

    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, (call) async {
      calls.add(call.method);
      if (call.method == 'getPosition' || call.method == 'getDuration') return 0;
      return null;
    });
    messenger.setMockStreamHandler(
      NativeAudioPlayerService.eventChannel,
      MockStreamHandler.inline(onListen: (args, sink) {
        nativeEvents.stream.listen((e) {
          if (e is PlatformException) {
            sink.error(code: e.code, message: e.message);
          } else {
            sink.success(e);
          }
        });
      }),
    );

    final settings = _MockSettings();
    when(() => settings.settingsListener).thenAnswer((_) => const Stream.empty());
    when(() => settings.playbackSpeed).thenReturn(1.0);
    when(() => settings.trimSilence).thenReturn(false);
    when(() => settings.volumeBoost).thenReturn(false);
    when(() => settings.fastForwardInterval).thenReturn(30);
    when(() => settings.rewindInterval).thenReturn(10);
    when(() => settings.pauseForInterruptions).thenReturn(true);
    when(() => settings.pinepodsUserId).thenReturn(null);

    service = _RecordingPlayer(repository: newInMemoryRepository(), settingsService: settings);
    await pumpEventQueue();
  });

  tearDown(() async {
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, null);
    messenger.setMockStreamHandler(NativeAudioPlayerService.eventChannel, null);
    await nativeEvents.close();
  });

  Future<void> startAndFail() async {
    await service.playEpisode(episode: buildEpisode(), resume: false);
    nativeEvents.add({'type': 'error', 'code': -1100, 'message': 'boom'});
    await pumpEventQueue();
  }

  test('an error event moves playback to the error state', () async {
    await startAndFail();
    expect(service.playingState.value, AudioState.error);
  });

  test('a paused report after the error does not mask it', () async {
    await startAndFail();
    nativeEvents.add({'type': 'playbackState', 'state': 'paused', 'position': 0, 'duration': 0});
    await pumpEventQueue();
    expect(service.playingState.value, AudioState.error);
  });

  test('play() after an error reloads the episode instead of resuming', () async {
    await startAndFail();
    calls.clear();

    await service.play();

    expect(calls, contains('playEpisode'));
    expect(calls, isNot(contains('play')));
  });

  test('play() while paused just resumes', () async {
    await service.playEpisode(episode: buildEpisode(), resume: false);
    nativeEvents.add({'type': 'playbackState', 'state': 'paused', 'position': 1000, 'duration': 60000});
    await pumpEventQueue();
    calls.clear();

    await service.play();

    expect(calls, contains('play'));
    expect(calls, isNot(contains('playEpisode')));
  });

  test('a stream-level error still reaches the error state', () async {
    await service.playEpisode(episode: buildEpisode(), resume: false);
    nativeEvents.add(PlatformException(code: '-3', message: 'Failed to load audio'));
    await pumpEventQueue();
    expect(service.playingState.value, AudioState.error);
  });

  group('with a second server address', () {
    const server = 'https://pods.example.com';
    const stream = '$server/api/data/stream/5?api_key=k';
    final original = ServerConnection.instance;
    late Set<String> alive;

    setUp(() async {
      alive = {server, 'http://10.0.0.2'};
      ServerConnection.instance = await testConnection(
        server: server,
        alternate: 'http://10.0.0.2',
        checker: (address, {proof, headers = const [], confirmed = false}) async =>
            alive.contains(address) ? AddressCheck.ok : AddressCheck.unreachable,
      );
      await ServerConnection.instance.recheck();
    });

    tearDown(() {
      ServerConnection.instance.dispose();
      ServerConnection.instance = original;
    });

    Future<void> playThenFail(String url) async {
      await service.playEpisode(episode: buildEpisode()..contentUrl = url, resume: false);
      nativeEvents.add({'type': 'playbackState', 'state': 'playing', 'position': 61000, 'duration': 600000});
      await pumpEventQueue();
      calls.clear();
      nativeEvents.add({'type': 'error', 'code': 2001, 'message': 'network'});
      await pumpEventQueue(times: 200);
    }

    test('a stream from the server restarts on the address that works', () async {
      alive = {'http://10.0.0.2'};
      await playThenFail(stream);
      expect(calls, contains('playEpisode'));
      expect(service.playingState.value, isNot(AudioState.error));
      expect(service.nowPlaying!.position, 61000);
    });

    test('the restarted stream still skips what it did before', () async {
      const ranges = [
        {'start': 30.0, 'end': 61.5}
      ];
      alive = {'http://10.0.0.2'};
      await service.playEpisode(episode: buildEpisode()..contentUrl = stream, resume: false);
      await service.applyEpisodeSkipSegments(silenceEnabled: false, silenceRanges: const [], adRanges: ranges);
      nativeEvents.add({'type': 'playbackState', 'state': 'playing', 'position': 61000, 'duration': 600000});
      await pumpEventQueue();
      calls.clear();
      nativeEvents.add({'type': 'error', 'code': 2001, 'message': 'network'});
      await pumpEventQueue(times: 200);
      expect(calls, contains('playEpisode'));
      expect(service.adRanges, [ranges, ranges]);
    });

    test('in the background it restarts where native failed, not at the last look', () async {
      const ranges = [
        {'start': 90.0, 'end': 120.0}
      ];
      alive = {'http://10.0.0.2'};
      final url = '$stream&type=youtube';
      await service.playEpisode(episode: buildEpisode()..contentUrl = url, resume: false);
      await service.applyEpisodeSkipSegments(silenceEnabled: false, silenceRanges: const [], adRanges: ranges);
      await service.suspend();
      nativeEvents.add({'type': 'playbackState', 'state': 'playing', 'position': 61000, 'duration': 600000});
      await pumpEventQueue();
      calls.clear();
      nativeEvents.add({'type': 'error', 'code': 2001, 'message': 'network', 'position': 69500});
      await pumpEventQueue(times: 200);
      expect(calls, contains('playEpisode'));
      expect(service.nowPlaying!.position, 69500);
      expect(service.adRanges, [ranges, ranges]);
    });

    test('with neither address working it is an error', () async {
      alive = {};
      await playThenFail(stream);
      expect(calls, isNot(contains('playEpisode')));
      expect(service.playingState.value, AudioState.error);
    });

    test('a stream from a podcast host is left alone', () async {
      await playThenFail('https://cdn.example/ep.mp3');
      expect(calls, isNot(contains('playEpisode')));
      expect(service.playingState.value, AudioState.error);
    });
  });
}
