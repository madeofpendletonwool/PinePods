// What the player does by itself while the app is in the background: no timers left running
// after a sleep timer, no local saves nobody needs, and the position still right when it is
// reported only now and then.

import 'dart:async';

import 'package:fake_async/fake_async.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/factories.dart';
import '../../support/fakes.dart';

class _MockSettings extends Mock implements SettingsService {}

class _MockRepository extends Mock implements Repository {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  late List<MethodCall> calls;
  late _MockRepository repository;

  setUpAll(registerCommonFallbacks);

  setUp(() {
    calls = [];
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, (call) async {
      calls.add(call);
      return call.method == 'getPosition' ? 5000 : null;
    });
    messenger.setMockStreamHandler(NativeAudioPlayerService.eventChannel,
        MockStreamHandler.inline(onListen: (args, sink) {}));
    repository = _MockRepository();
    when(() => repository.loadQueue()).thenAnswer((_) async => []);
    when(() => repository.saveEpisode(any())).thenAnswer((i) async => i.positionalArguments.first as Episode);
  });

  tearDown(() {
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, null);
    messenger.setMockStreamHandler(NativeAudioPlayerService.eventChannel, null);
  });

  NativeAudioPlayerService create(FakeAsync async) {
    final settings = _MockSettings();
    when(() => settings.settingsListener).thenAnswer((_) => const Stream.empty());
    when(() => settings.playbackSpeed).thenReturn(1.0);
    when(() => settings.trimSilence).thenReturn(false);
    when(() => settings.volumeBoost).thenReturn(false);
    when(() => settings.fastForwardInterval).thenReturn(30);
    when(() => settings.rewindInterval).thenReturn(10);
    when(() => settings.pauseForInterruptions).thenReturn(true);
    when(() => settings.keepSleepTimer).thenReturn(false);
    when(() => settings.shakeToContinue).thenReturn(false);
    when(() => settings.sleepFadeSeconds).thenReturn(8);
    final service = NativeAudioPlayerService(repository: repository, settingsService: settings);
    async.elapse(const Duration(seconds: 1));
    return service;
  }

  /// Straight to the listener: a mock stream handler answers outside the fake time.
  void native(FakeAsync async, Map<String, Object?> event) {
    unawaited(messenger.handlePlatformMessage(NativeAudioPlayerService.eventChannel.name,
        NativeAudioPlayerService.eventChannel.codec.encodeSuccessEnvelope(event), (_) {}));
    async.flushMicrotasks();
  }

  void playing(FakeAsync async, int positionMs) {
    native(async, {
      'type': 'playbackState',
      'state': 'playing',
      'position': positionMs,
      'bufferedPosition': 0,
      'duration': 3600000,
      'speed': 1.0,
    });
  }

  void play(FakeAsync async, NativeAudioPlayerService service) {
    unawaited(service.playEpisode(episode: buildEpisode()));
    async.flushMicrotasks();
    playing(async, 1000);
  }

  int saves() => verify(() => repository.saveEpisode(any())).callCount;

  test('a cancelled sleep timer leaves nothing running', () {
    fakeAsync((async) {
      final service = create(async);
      final before = async.pendingTimers.length;
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(minutes: 30)));
      async.elapse(const Duration(minutes: 1));
      service.sleep(Sleep(type: SleepType.none));
      async.flushMicrotasks();
      expect(async.pendingTimers.length, before);
    });
  });

  test('a sleep timer looks at the clock rarely, then fades out and pauses on time', () {
    // The timer goes by the wall clock, which fakeAsync doesn't move: give it an end that is
    // already within the fade, and count looks for one that isn't.
    fakeAsync((async) {
      final service = create(async);
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(minutes: 30)));
      calls.clear();
      expect(async.pendingTimers.last.duration, const Duration(seconds: 30));

      service.sleep(Sleep(type: SleepType.time, duration: const Duration(seconds: 4)));
      expect(async.pendingTimers.last.duration, const Duration(milliseconds: 500));
      final volume = calls.latest('setVolume').arguments['volume'] as double;
      expect(volume, closeTo(0.5, 0.05));

      service.sleep(Sleep(type: SleepType.time));
      async.flushMicrotasks();
      expect(calls.map((c) => c.method), contains('pause'));
    });
  });

  test('stopping at the end of a chapter asks for every second of the position', () {
    fakeAsync((async) {
      final service = create(async);
      Object? precise() => calls.latest('setPrecisePosition').arguments['enabled'];

      service.sleep(Sleep(type: SleepType.chapter));
      async.flushMicrotasks();
      expect(precise(), isTrue);
      service.sleep(Sleep(type: SleepType.none));
      async.flushMicrotasks();
      expect(precise(), isFalse);
    });
  });

  test('the position is saved on the device only while the app is open', () {
    fakeAsync((async) {
      final service = create(async);
      play(async, service);
      clearInteractions(repository);
      async.elapse(const Duration(minutes: 1));
      expect(saves(), 4);

      unawaited(service.suspend());
      async.flushMicrotasks();
      expect(saves(), 1, reason: 'going to the background');
      async.elapse(const Duration(minutes: 10));
      verifyNever(() => repository.saveEpisode(any()));

      // The next episode starting in the background saves its start, not every few seconds.
      play(async, service);
      expect(saves(), 1);
      async.elapse(const Duration(minutes: 10));
      verifyNever(() => repository.saveEpisode(any()));

      unawaited(service.resume());
      async.elapse(const Duration(minutes: 1));
      expect(saves(), 4, reason: 'back on screen with the episode still playing');
      unawaited(service.stop());
      async.elapse(const Duration(seconds: 1));
    });
  });

  test('a stream that fails near its end finishes even if the last known position is older', () {
    fakeAsync((async) {
      final service = create(async);
      play(async, service);
      playing(async, 3565000);
      native(async, {'type': 'error', 'code': 2001, 'message': 'gone', 'position': 3574000});
      async.elapse(const Duration(seconds: 1));
      expect(service.playingState.value, AudioState.stopped);
    });
  });

  test('a failed item that reads zero keeps the last known position', () {
    fakeAsync((async) {
      final service = create(async);
      play(async, service);
      playing(async, 3580000);
      native(async, {'type': 'error', 'code': 2001, 'message': 'gone', 'position': 0});
      async.elapse(const Duration(seconds: 1));
      expect(service.playingState.value, AudioState.stopped);
    });
  });
}

extension on List<MethodCall> {
  MethodCall latest(String method) => lastWhere((c) => c.method == method);
}
