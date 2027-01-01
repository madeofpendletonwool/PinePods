// "Keep sleep timer on": off unless turned on; when on, the last timer starts
// again when playback starts — not after a seek, not in the car, and only in
// its time window.

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/in_memory_repository.dart';

class _MockSettings extends Mock implements SettingsService {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  late StreamController<Object?> nativeEvents;
  late _MockSettings settings;
  late NativeAudioPlayerService service;
  late List<Sleep> sleeps;
  var carConnected = false;
  var lastSleepTimer = '';

  Future<void> state(String s) async {
    nativeEvents.add({'type': 'playbackState', 'state': s, 'position': 0, 'bufferedPosition': 0, 'duration': 0, 'speed': 1.0});
    await pumpEventQueue();
  }

  Sleep? current() => sleeps.isEmpty ? null : sleeps.last;

  setUp(() async {
    carConnected = false;
    lastSleepTimer = '';
    nativeEvents = StreamController<Object?>.broadcast();
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, (call) async {
      if (call.method == 'isCarConnected') return carConnected;
      if (call.method == 'getPosition' || call.method == 'getDuration') return 0;
      return null;
    });
    messenger.setMockStreamHandler(
      NativeAudioPlayerService.eventChannel,
      MockStreamHandler.inline(onListen: (args, sink) {
        nativeEvents.stream.listen(sink.success);
      }),
    );

    settings = _MockSettings();
    when(() => settings.settingsListener).thenAnswer((_) => const Stream.empty());
    when(() => settings.pinepodsUserId).thenReturn(null);
    when(() => settings.keepSleepTimer).thenReturn(false);
    when(() => settings.shakeToContinue).thenReturn(false);
    when(() => settings.sleepFadeSeconds).thenReturn(8);
    when(() => settings.sleepTimerWindow).thenReturn('');
    when(() => settings.lastSleepTimer).thenAnswer((_) => lastSleepTimer);
    when(() => settings.lastSleepTimer = any()).thenAnswer((i) {
      return lastSleepTimer = i.positionalArguments.first as String;
    });

    service = NativeAudioPlayerService(repository: newInMemoryRepository(), settingsService: settings);
    sleeps = [];
    service.sleepStream!.listen(sleeps.add);
    await pumpEventQueue();
    await Future<void>.delayed(const Duration(milliseconds: 50));
  });

  tearDown(() {
    service.sleep(Sleep(type: SleepType.none));
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, null);
  });

  test('is off by default: playing starts no timer', () async {
    lastSleepTimer = 'time:30';
    await state('playing');
    expect(current(), isNull);
  });

  test('picking a timer remembers it', () async {
    service.sleep(Sleep(type: SleepType.episodes, episodeCount: 3));
    expect(lastSleepTimer, 'episodes:3');
  });

  group('when on', () {
    setUp(() {
      when(() => settings.keepSleepTimer).thenReturn(true);
      lastSleepTimer = 'time:30';
    });

    test('starts the last timer when playback starts', () async {
      await state('playing');
      expect(current()?.type, SleepType.time);
      expect(current()?.duration, const Duration(minutes: 30));
    });

    test('a seek does not start it again, a pause and play does', () async {
      await state('playing');
      service.sleep(Sleep(type: SleepType.none));
      await state('buffering');
      await state('playing');
      expect(current()?.type, SleepType.none);

      await state('paused');
      await state('playing');
      expect(current()?.type, SleepType.time);
    });

    test('never starts in the car', () async {
      carConnected = true;
      await state('playing');
      expect(current(), isNull);
    });

    test('only starts inside its time window', () async {
      final now = DateTime.now();
      final minute = now.hour * 60 + now.minute;
      when(() => settings.sleepTimerWindow)
          .thenReturn(SleepWindow((minute + 60) % 1440, (minute + 120) % 1440).encode());
      await state('playing');
      expect(current(), isNull);

      await state('paused');
      when(() => settings.sleepTimerWindow)
          .thenReturn(SleepWindow((minute + 1380) % 1440, (minute + 60) % 1440).encode());
      await state('playing');
      expect(current()?.type, SleepType.time);
    });
  });

  group('stored forms', () {
    test('timers round-trip', () {
      for (final s in [
        Sleep(type: SleepType.time, duration: const Duration(minutes: 45)),
        Sleep(type: SleepType.episodes, episodeCount: 4),
        Sleep(type: SleepType.episode),
        Sleep(type: SleepType.chapter),
      ]) {
        expect(Sleep.decode(s.encode()), s);
      }
      expect(Sleep.decode(''), isNull);
      expect(Sleep.decode('time:0'), isNull);
    });

    test('a window can wrap past midnight', () {
      final w = SleepWindow.decode('1320-360')!;
      expect(w.contains(DateTime(2026, 1, 1, 23, 30)), isTrue);
      expect(w.contains(DateTime(2026, 1, 1, 5, 59)), isTrue);
      expect(w.contains(DateTime(2026, 1, 1, 6, 0)), isFalse);
      expect(w.contains(DateTime(2026, 1, 1, 12, 0)), isFalse);
      expect(SleepWindow.decode(''), isNull);
      expect(SleepWindow.decode('600-600'), isNull);
    });
  });
}
