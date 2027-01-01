// "Shake to continue": a shake during the fade-out only turns the volume back up, one after the
// sleep timer stopped playback goes on from there, and both start the same timer again. Native
// notices the shake and keeps the time; see SleepShake.kt.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/entities/chapter.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/factories.dart';
import '../../support/fakes.dart';
import '../../support/in_memory_repository.dart';

class _MockSettings extends Mock implements SettingsService {}

class _MockPinepodsAudio extends Mock implements PinepodsAudioService {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  late StreamController<Object?> nativeEvents;
  late StreamController<String> settingChanges;
  late _MockSettings settings;
  late _MockPinepodsAudio pinepods;
  late NativeAudioPlayerService service;
  late List<MethodCall> calls;
  late List<Sleep> sleeps;
  late int position;

  setUpAll(registerCommonFallbacks);

  setUp(() async {
    calls = [];
    sleeps = [];
    position = 100000;
    nativeEvents = StreamController<Object?>.broadcast();
    settingChanges = StreamController<String>.broadcast();
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, (call) async {
      calls.add(call);
      if (call.method == 'isCarConnected') return false;
      if (call.method == 'getPosition') return position;
      if (call.method == 'seek') position = call.arguments['position'] as int;
      return null;
    });
    messenger.setMockStreamHandler(
      NativeAudioPlayerService.eventChannel,
      MockStreamHandler.inline(onListen: (args, sink) {
        nativeEvents.stream.listen(sink.success);
      }),
    );

    settings = _MockSettings();
    when(() => settings.settingsListener).thenAnswer((_) => settingChanges.stream);
    when(() => settings.pinepodsUserId).thenReturn(null);
    when(() => settings.playbackSpeed).thenReturn(1.0);
    when(() => settings.trimSilence).thenReturn(false);
    when(() => settings.volumeBoost).thenReturn(false);
    when(() => settings.fastForwardInterval).thenReturn(30);
    when(() => settings.rewindInterval).thenReturn(10);
    when(() => settings.pauseForInterruptions).thenReturn(true);
    when(() => settings.keepSleepTimer).thenReturn(false);
    when(() => settings.sleepTimerWindow).thenReturn('');
    when(() => settings.lastSleepTimer).thenReturn('time:30');
    when(() => settings.shakeToContinue).thenReturn(true);
    when(() => settings.sleepFadeSeconds).thenReturn(8);
    when(() => settings.shakeSensitivity).thenReturn(ShakeSensitivity.high);
    when(() => settings.turnToContinue).thenReturn(true);

    pinepods = _MockPinepodsAudio();
    when(() => pinepods.onPause()).thenAnswer((_) async {});
    when(() => pinepods.markCurrentEpisodeCompleted()).thenReturn(true);
    when(() => pinepods.updateEpisodeDurationIfNeeded(any())).thenAnswer((_) async {});

    service = NativeAudioPlayerService(repository: newInMemoryRepository(), settingsService: settings)
      ..setPinepodsAudioService(pinepods);
    service.sleepStream.listen(sleeps.add);
    await pumpEventQueue();
    await Future<void>.delayed(const Duration(milliseconds: 50));
  });

  tearDown(() async {
    service.sleep(Sleep(type: SleepType.none));
    await pumpEventQueue();
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, null);
    messenger.setMockStreamHandler(NativeAudioPlayerService.eventChannel, null);
  });

  Future<void> settle() async {
    await pumpEventQueue();
    await Future<void>.delayed(const Duration(milliseconds: 20));
    await pumpEventQueue();
  }

  Future<void> state(String s) async {
    nativeEvents.add({
      'type': 'playbackState',
      'state': s,
      'position': position,
      'bufferedPosition': 0,
      'duration': 600000,
      'speed': 1.0,
    });
    await settle();
  }

  Future<void> shake({int? fadeStart}) async {
    nativeEvents.add({'type': 'shake', 'fadeStart': ?fadeStart});
    await settle();
  }

  Future<void> start({List<Chapter>? chapters}) async {
    final episode = buildEpisode()..chapters = chapters ?? [];
    await service.playEpisode(episode: episode, resume: false);
    await state('playing');
    calls.clear();
    sleeps.clear();
  }

  List<String> methods() => calls.map((c) => c.method).toList();
  Iterable<MethodCall> all(String method) => calls.where((c) => c.method == method);

  final timer = Sleep(type: SleepType.time, duration: const Duration(milliseconds: 600));

  /// Plays until the timer has paused.
  Future<void> sleepRunsOut() async {
    service.sleep(timer.again());
    // The fade goes in steps of half a second.
    await Future<void>.delayed(const Duration(milliseconds: 1100));
    await state('paused');
    expect(sleeps.last.type, SleepType.none);
  }

  group('during the fade-out', () {
    test('only the volume goes back up and the timer starts again', () async {
      await start();
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(seconds: 5)));
      await settle();
      expect(all('watchShake').single.arguments, {
        'sensitivity': 'high',
        'turns': true,
        'fadeInMs': 0,
        'endsInMs': closeTo(5000, 100),
      });
      expect(all('setVolume').last.arguments['volume'], lessThan(0.7));
      final before = sleeps.last;
      calls.clear();

      await shake(fadeStart: 97000);
      expect(all('setVolume').first.arguments['volume'], 1.0);
      expect(methods(), isNot(contains('seek')));
      expect(methods(), isNot(contains('pause')));
      expect(methods(), isNot(contains('play')));
      expect(sleeps.last, before);
      expect(sleeps.last.endTime.isAfter(before.endTime), isTrue);
    });

    test('the accelerometer is left alone until shortly before it', () async {
      await start();
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(minutes: 5)));
      await settle();
      expect(methods(), isNot(contains('watchShake')));
      await shake();
      expect(sleeps, hasLength(1), reason: 'nothing to continue yet');
    });

    test('a cancelled timer stops listening', () async {
      await start();
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(seconds: 5)));
      service.sleep(Sleep(type: SleepType.none));
      await settle();
      expect(methods(), contains('stopShake'));
      await shake();
      expect(sleeps.last.type, SleepType.none);
    });

    test('a shake the timer overtook plays on without going back', () async {
      await start();
      service.sleep(timer.again());
      // Sent during the fade, but only read once the timer has run out.
      await Future<void>.delayed(const Duration(milliseconds: 550));
      while (sleeps.last.type != SleepType.none) {
        await Future<void>.delayed(const Duration(milliseconds: 1));
      }
      // Native leaves out where to go back to: it began while there was still sound.
      nativeEvents.add({'type': 'shake'});
      await settle();
      final order = methods();
      expect(order, isNot(contains('seek')));
      expect(order.lastIndexOf('play'), greaterThan(order.indexOf('pause')));
      final volumes = all('setVolume').map((c) => c.arguments['volume'] as double).toList();
      expect(volumes.last, greaterThan(0), reason: 'never left silent');
      expect(sleeps.last, timer);
    });
  });

  group('with another length of the fade-out', () {
    Future<void> change(int seconds) async {
      when(() => settings.sleepFadeSeconds).thenReturn(seconds);
      settingChanges.add('sleepFadeSeconds');
      await settle();
    }

    double volume() => all('setVolume').last.arguments['volume'] as double;

    test('a shake counts from where that begins', () async {
      when(() => settings.sleepFadeSeconds).thenReturn(30);
      await start();
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(milliseconds: 30800)));
      await settle();
      expect(volume(), 1.0);
      expect(all('watchShake').single.arguments['fadeInMs'], closeTo(800, 100));
      expect(all('watchShake').single.arguments['endsInMs'], closeTo(30800, 100));
    });

    test('a running timer follows a change', () async {
      when(() => settings.sleepFadeSeconds).thenReturn(5);
      await start();
      service.sleep(Sleep(type: SleepType.time, duration: const Duration(seconds: 15)));
      await settle();
      expect(volume(), 1.0);
      expect(methods(), isNot(contains('watchShake')));

      // Now it is halfway through the fade.
      await change(30);
      expect(volume(), closeTo(0.5, 0.05));
      expect(all('watchShake').single.arguments['fadeInMs'], 0);

      // And now it hasn't begun.
      await change(10);
      expect(volume(), 1.0);
      expect(methods().last, isNot('watchShake'));
      expect(methods(), contains('stopShake'));
      expect(sleeps, hasLength(1), reason: 'still the same timer');
    });

    test('changes nothing without a timed sleep', () async {
      await start();
      await change(30);
      service.sleep(Sleep(type: SleepType.episode));
      await settle();
      calls.clear();
      await change(5);
      expect(calls, isEmpty);
    });
  });

  group('after the sleep timer paused', () {
    test('goes back to where the fade started, with the same timer', () async {
      await start();
      await sleepRunsOut();
      expect(all('pause').single.arguments, {'sensitivity': 'high', 'turns': true});
      calls.clear();

      // Eight seconds at double speed.
      await shake(fadeStart: 84000);
      expect(all('seek').single.arguments['position'], 84000);
      final order = methods();
      expect(order.where((m) => m == 'play'), hasLength(1));
      expect(order.indexOf('play'), greaterThan(order.indexOf('seek')));
      expect(sleeps.last, timer);
      verify(() => pinepods.playerMoved(to: 84.0)).called(1);
    });

    test('never goes forward', () async {
      await start();
      await sleepRunsOut();
      calls.clear();
      await shake(fadeStart: 100500);
      expect(methods(), isNot(contains('seek')));
      expect(methods(), contains('play'));
    });

    test('a pause by anything else is left alone', () async {
      await start();
      service.sleep(Sleep(type: SleepType.chapter));
      await service.pause();
      expect(all('pause').single.arguments, isNull);
      calls.clear();
      await shake();
      expect(calls, isEmpty);
    });

    test('a kept timer does not start as well', () async {
      when(() => settings.keepSleepTimer).thenReturn(true);
      await start();
      await sleepRunsOut();
      sleeps.clear();
      await shake(fadeStart: 97000);
      await state('playing');
      expect(sleeps, [timer]);
    });

    final closes = <String, Future<void> Function()>{
      'play': () => service.play(),
      'pause': () => service.pause(),
      'stop': () => service.stop(),
      'seek': () => service.seek(position: 20),
      'rewind': () => service.rewind(),
      'fast forward': () => service.fastForward(),
      'another episode': () => service.playEpisode(episode: buildEpisode(guid: 'other')),
      'a new timer': () async => service.sleep(Sleep(type: SleepType.episode)),
      'cancelling the timer': () async => service.sleep(Sleep(type: SleepType.none)),
      'turning the setting off': () async {
        when(() => settings.shakeToContinue).thenReturn(false);
        settingChanges.add('shakeToContinue');
      },
    };
    for (final MapEntry(key: what, value: act) in closes.entries) {
      test('$what ends it', () async {
        await start();
        await sleepRunsOut();
        await act();
        await settle();
        calls.clear();
        sleeps.clear();
        await shake(fadeStart: 97000);
        expect(calls, isEmpty);
        expect(sleeps, isEmpty);
      });
    }
  });

  group('without a fade', () {
    test('the end of a chapter goes on exactly there', () async {
      await start(chapters: [
        Chapter(title: 'One', startTime: 0, imageUrl: null, url: null),
        Chapter(title: 'Two', startTime: 101, imageUrl: null, url: null),
      ]);
      service.sleep(Sleep(type: SleepType.chapter));
      position = 101200;
      await state('playing');
      expect(all('pause').single.arguments, isNotNull);
      await state('paused');
      calls.clear();

      await shake();
      expect(methods(), isNot(contains('seek')));
      expect(methods(), contains('play'));
      await state('playing');
      expect(sleeps.last.type, SleepType.chapter, reason: 'the chapter end just passed does not count again');
      expect(methods(), isNot(contains('pause')));

      // One shake is enough.
      calls.clear();
      await shake();
      expect(calls, isEmpty);
    });

    Future<void> episodeEnds() async {
      nativeEvents.add({'type': 'completed'});
      await settle();
    }

    test('the end of the episodes goes on with what would have played', () async {
      var started = 0;
      when(() => pinepods.nextAfterCompleted()).thenAnswer((_) async => () async {
            started++;
            return true;
          });
      await start();
      service.sleep(Sleep(type: SleepType.episodes, episodeCount: 1));
      await episodeEnds();
      expect(all('stop').single.arguments, {'sensitivity': 'high', 'turns': true});
      expect(started, 0);

      await shake();
      expect(started, 1);
      // Completed once, not again.
      verify(() => pinepods.markCurrentEpisodeCompleted()).called(1);
      verifyNever(() => pinepods.handleEpisodeCompleted());
      expect(methods(), isNot(contains('seek')));
      expect(sleeps.last, Sleep(type: SleepType.episodes, episodeCount: 1));
    });

    test('with nothing that would have played, nothing listens or starts', () async {
      when(() => pinepods.nextAfterCompleted()).thenAnswer((_) async => null);
      await start();
      service.sleep(Sleep(type: SleepType.episode));
      await episodeEnds();
      expect(all('stop').single.arguments, isNull);
      calls.clear();
      await shake();
      expect(calls, isEmpty);
      expect(sleeps.last.type, SleepType.none);
      expect(service.playingState.value, AudioState.stopped);
    });

    test('an episode the app does not track has nothing after it', () async {
      when(() => pinepods.markCurrentEpisodeCompleted()).thenReturn(false);
      await start();
      service.sleep(Sleep(type: SleepType.episode));
      await episodeEnds();
      expect(all('stop').single.arguments, isNull);
      verifyNever(() => pinepods.nextAfterCompleted());
    });

    test('when it can no longer start, no timer is left running', () async {
      when(() => pinepods.nextAfterCompleted()).thenAnswer((_) async => () async => false);
      await start();
      service.sleep(Sleep(type: SleepType.episode));
      await episodeEnds();
      await shake();
      expect(sleeps.last.type, SleepType.none);
      expect(service.playingState.value, AudioState.stopped);
    });

    test('an episode started while looking is not stopped', () async {
      final next = Completer<Future<bool> Function()?>();
      when(() => pinepods.nextAfterCompleted()).thenAnswer((_) => next.future);
      await start();
      service.sleep(Sleep(type: SleepType.episode));
      await episodeEnds();
      await service.playEpisode(episode: buildEpisode(guid: 'other'));
      await state('playing');
      next.complete(() async => true);
      await settle();
      expect(methods(), isNot(contains('stop')));
    });

    test('an episode that ends by itself offers nothing', () async {
      when(() => pinepods.handleEpisodeCompleted()).thenAnswer((_) async => false);
      await start();
      await episodeEnds();
      verify(() => pinepods.handleEpisodeCompleted()).called(1);
      expect(all('stop').single.arguments, isNull);
      calls.clear();
      await shake();
      expect(calls, isEmpty);
    });

    test('an episode that ends during the fade follows the normal rules', () async {
      when(() => pinepods.handleEpisodeCompleted()).thenAnswer((_) async => false);
      await start();
      service.sleep(timer.again());
      await settle();
      await episodeEnds();
      verify(() => pinepods.handleEpisodeCompleted()).called(1);
      await Future<void>.delayed(const Duration(milliseconds: 1100));
      calls.clear();
      await shake(fadeStart: 97000);
      expect(methods(), isNot(contains('play')));
      expect(methods(), isNot(contains('playEpisode')));
      expect(methods(), isNot(contains('seek')));
    });
  });

  test('off: nothing listens and a shake does nothing', () async {
    when(() => settings.shakeToContinue).thenReturn(false);
    await start();
    await sleepRunsOut();
    expect(all('pause').single.arguments, isNull);
    expect(methods(), isNot(contains('watchShake')));
    calls.clear();
    sleeps.clear();
    await shake(fadeStart: 97000);
    expect(calls, isEmpty);
    expect(sleeps, isEmpty);
  });
}
