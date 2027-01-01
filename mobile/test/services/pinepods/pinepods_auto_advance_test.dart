// End-of-episode advance. Near the end the next episode is worked out ahead of
// time, so completion starts it without waiting on the server.

import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:rxdart/rxdart.dart';

import '../../support/factories.dart';
import '../../support/fakes.dart';

class MockPinepodsService extends Mock implements PinepodsService {}

class MockSettingsBloc extends Mock implements SettingsBloc {}

void main() {
  late MockAudioPlayerService audio;
  late MockPinepodsService api;
  late PinepodsAudioService service;
  late BehaviorSubject<PositionState> positions;
  late MockSettingsBloc settingsBloc;
  late AppSettings settings;

  setUpAll(registerCommonFallbacks);

  setUp(() async {
    audio = MockAudioPlayerService();
    api = MockPinepodsService();
    settingsBloc = MockSettingsBloc();
    service = PinepodsAudioService(audio, api, settingsBloc);
    positions = BehaviorSubject<PositionState>();
    addTearDown(service.dispose);
    addTearDown(positions.close);

    settings = AppSettings.sensibleDefaults()
        .copyWith(pinepodsUserId: 42, pinepodsServer: 'https://pods.example', pinepodsApiKey: 'key');
    when(() => settingsBloc.currentSettings).thenAnswer((_) => settings);
    when(() => settingsBloc.syncAutoPlayQueue()).thenAnswer((_) async {});
    when(() => audio.playPosition).thenAnswer((_) => positions.stream);
    when(() => audio.findDownloadedEpisode(any())).thenAnswer((_) async => null);
    when(() => audio.playEpisode(
          episode: any(named: 'episode'),
          resume: any(named: 'resume'),
          playbackSpeed: any(named: 'playbackSpeed'),
        )).thenAnswer((_) async {});
    when(() => api.setCredentials(any(), any())).thenReturn(null);
    when(() => api.getPodcastIdFromEpisode(any(), any(), any())).thenAnswer((_) async => 7);
    when(() => api.fetchPodcasting2Data(any(), any())).thenAnswer((_) async => null);
    when(() => api.getPlayEpisodeDetails(any(), any(), any())).thenAnswer(
      (_) async => PlayEpisodeDetails(playbackSpeed: 1.0, startSkip: 0, endSkip: 0),
    );
    when(() => api.getAutoPlayNextStatus(any(), any())).thenAnswer((_) async => false);
    when(() => api.markEpisodeCompleted(any(), any(), any())).thenAnswer((_) async => true);

    await service.playPinepodsEpisode(pinepodsEpisode: buildPinepodsEpisode(episodeId: 101), resume: false);
    clearInteractions(audio);
  });

  Episode started() => verify(() => audio.playEpisode(
        episode: captureAny(named: 'episode'),
        resume: any(named: 'resume'),
        playbackSpeed: any(named: 'playbackSpeed'),
      )).captured.single as Episode;

  void queue(List<int> ids) => when(() => api.getQueuedEpisodes(any())).thenAnswer(
        (_) async => [for (final id in ids) buildPinepodsEpisode(episodeId: id, episodeTitle: 'Episode $id')],
      );

  void nearEnd() => positions.add(PositionState(
        position: const Duration(seconds: 550),
        length: const Duration(seconds: 600),
        percentage: 91,
      ));

  test('the next episode is resolved near the end and started without asking again', () async {
    queue([101, 202]);
    positions.add(PositionState(
      position: const Duration(seconds: 550),
      length: const Duration(seconds: 600),
      percentage: 91,
    ));

    service.prefetchNextIfNearEnd();
    await pumpEventQueue();
    verify(() => api.getQueuedEpisodes(42)).called(1);

    expect(await service.handleEpisodeCompleted(), isTrue);
    expect(started().title, 'Episode 202');
    verifyNever(() => api.getQueuedEpisodes(any()));
  });

  test('nothing is resolved early while the episode is far from its end', () async {
    queue([101, 202]);
    positions.add(PositionState(
      position: const Duration(seconds: 60),
      length: const Duration(seconds: 600),
      percentage: 10,
    ));

    service.prefetchNextIfNearEnd();
    await pumpEventQueue();
    verifyNever(() => api.getQueuedEpisodes(any()));

    expect(await service.handleEpisodeCompleted(), isTrue);
    expect(started().title, 'Episode 202');
  });

  test('an empty queue stops playback', () async {
    queue([101]);
    expect(await service.handleEpisodeCompleted(), isFalse);
  });

  test('with queue auto-play off the queue is not started', () async {
    queue([101, 202]);
    settings = settings.copyWith(autoPlayQueue: false);
    expect(await service.handleEpisodeCompleted(), isFalse);
    verifyNever(() => audio.playEpisode(
          episode: any(named: 'episode'),
          resume: any(named: 'resume'),
          playbackSpeed: any(named: 'playbackSpeed'),
        ));
  });

  test('queue auto-play turned off after the next episode was picked is honoured', () async {
    queue([101, 202]);
    positions.add(PositionState(
      position: const Duration(seconds: 550),
      length: const Duration(seconds: 600),
      percentage: 91,
    ));
    service.prefetchNextIfNearEnd();
    await pumpEventQueue();

    settings = settings.copyWith(autoPlayQueue: false);
    expect(await service.handleEpisodeCompleted(), isFalse);
  });

  test('queue auto-play turned off in another app is honoured', () async {
    queue([101, 202]);
    when(() => settingsBloc.syncAutoPlayQueue()).thenAnswer((_) async {
      settings = settings.copyWith(autoPlayQueue: false);
    });
    expect(await service.handleEpisodeCompleted(), isFalse);
  });

  test('queue auto-play turned on after nothing was picked is honoured', () async {
    queue([101, 202]);
    settings = settings.copyWith(autoPlayQueue: false);
    nearEnd();
    service.prefetchNextIfNearEnd();
    await pumpEventQueue();

    settings = settings.copyWith(autoPlayQueue: true);
    expect(await service.handleEpisodeCompleted(), isTrue);
    expect(started().title, 'Episode 202');
  });

  group('the player only waits for a next episode when there is one', () {
    List<bool> told() => verify(() => audio.expectNextEpisode(captureAny())).captured.cast<bool>();

    Future<void> play({int? playlistId}) async {
      await service.playPinepodsEpisode(
          pinepodsEpisode: buildPinepodsEpisode(episodeId: 101), resume: false, playlistId: playlistId);
      await pumpEventQueue();
    }

    test('with queue auto-play on', () async {
      await play();
      expect(told().last, isTrue);
    });

    test('with queue auto-play off', () async {
      settings = settings.copyWith(autoPlayQueue: false);
      await play();
      expect(told().last, isFalse);
      nearEnd();
      service.prefetchNextIfNearEnd();
      await pumpEventQueue();
      expect(told(), [false]);
    });

    test('with queue auto-play off but a playlist playing', () async {
      settings = settings.copyWith(autoPlayQueue: false);
      await play(playlistId: 5);
      expect(told().last, isTrue);
    });

    test('with queue auto-play off but auto-play next on for the podcast', () async {
      settings = settings.copyWith(autoPlayQueue: false);
      when(() => api.getAutoPlayNextStatus(any(), any())).thenAnswer((_) async => true);
      await play();
      expect(told().last, isTrue);
    });

    test('with an empty queue', () async {
      queue([101]);
      await play();
      nearEnd();
      service.prefetchNextIfNearEnd();
      await pumpEventQueue();
      expect(told().last, isFalse);
    });
  });

  test('with queue auto-play off the podcast\'s auto-play next still works', () async {
    settings = settings.copyWith(autoPlayQueue: false);
    queue([101, 202]);
    when(() => api.getAutoPlayNextStatus(any(), any())).thenAnswer((_) async => true);
    when(() => api.getNextPodcastEpisode(101, 42)).thenAnswer(
      (_) async => buildPinepodsEpisode(episodeId: 102, episodeTitle: 'Next in podcast'),
    );
    expect(await service.handleEpisodeCompleted(), isTrue);
    expect(started().title, 'Next in podcast');
  });

  group('with auto-play next on for the podcast', () {
    setUp(() async {
      when(() => api.getAutoPlayNextStatus(any(), any())).thenAnswer((_) async => true);
      when(() => api.getNextPodcastEpisode(101, 42)).thenAnswer(
        (_) async => buildPinepodsEpisode(episodeId: 102, episodeTitle: 'Next in podcast'),
      );
      queue([101, 202]);
      await service.playPinepodsEpisode(pinepodsEpisode: buildPinepodsEpisode(episodeId: 101), resume: false);
      await pumpEventQueue();
      clearInteractions(audio);
    });

    test('the next episode of the podcast plays, not the queue', () async {
      expect(await service.handleEpisodeCompleted(), isTrue);
      expect(started().title, 'Next in podcast');
    });

    test('also when it was resolved near the end', () async {
      positions.add(PositionState(
        position: const Duration(seconds: 550),
        length: const Duration(seconds: 600),
        percentage: 91,
      ));
      service.prefetchNextIfNearEnd();
      await pumpEventQueue();
      expect(await service.handleEpisodeCompleted(), isTrue);
      expect(started().title, 'Next in podcast');
    });
  });

  test('auto-play next switched on while the episode plays is honoured', () async {
    queue([101, 202]);
    when(() => api.getNextPodcastEpisode(101, 42)).thenAnswer(
      (_) async => buildPinepodsEpisode(episodeId: 102, episodeTitle: 'Next in podcast'),
    );
    positions.add(PositionState(
      position: const Duration(seconds: 550),
      length: const Duration(seconds: 600),
      percentage: 91,
    ));
    service.prefetchNextIfNearEnd();
    await pumpEventQueue();

    // The user turns it on in the last minute and a half.
    when(() => api.getAutoPlayNextStatus(any(), any())).thenAnswer((_) async => true);
    service.autoPlayNextChanged(7);

    expect(await service.handleEpisodeCompleted(), isTrue);
    expect(started().title, 'Next in podcast');
  });

  test('a half-heard queued episode carries on where it was left', () async {
    when(() => api.getQueuedEpisodes(any())).thenAnswer((_) async => [
          buildPinepodsEpisode(episodeId: 101),
          buildPinepodsEpisode(episodeId: 202, episodeDuration: 1800, listenDuration: 700),
        ]);
    when(() => api.getEpisodeMetadata(202, 42, isYoutube: any(named: 'isYoutube')))
        .thenAnswer((_) async => buildPinepodsEpisode(episodeId: 202, listenDuration: 720));

    expect(await service.handleEpisodeCompleted(), isTrue);
    final call = verify(() => audio.playEpisode(
          episode: captureAny(named: 'episode'),
          resume: captureAny(named: 'resume'),
          playbackSpeed: any(named: 'playbackSpeed'),
        )).captured;
    expect((call[0] as Episode).position, 720000);
    expect(call[1], isTrue);
  });

  group('what would play next, without starting it', () {
    test('is what completion starts', () async {
      queue([101, 202]);
      expect(service.markCurrentEpisodeCompleted(), isTrue);
      final start = await service.nextAfterCompleted();
      verifyNever(() => audio.playEpisode(
            episode: any(named: 'episode'),
            resume: any(named: 'resume'),
            playbackSpeed: any(named: 'playbackSpeed'),
          ));
      expect(await start!(), isTrue);
      expect(started().title, 'Episode 202');
    });

    test('is nothing with an empty queue', () async {
      queue([101]);
      expect(await service.nextAfterCompleted(), isNull);
    });
  });
}
