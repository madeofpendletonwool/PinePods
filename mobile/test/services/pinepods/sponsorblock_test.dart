// SponsorBlock for YouTube videos (#618, #1205): the per-user settings, and
// handing a video's segments to the player as ranges to skip.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/youtube_channel.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

import '../../support/factories.dart';
import '../../support/fakes.dart';

class _MockPinepodsService extends Mock implements PinepodsService {}

class _MockSettingsBloc extends Mock implements SettingsBloc {}

void main() {
  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) {
    return PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key-1');
  }

  const segments = [
    {
      'segment_id': 4,
      'kind': 'ad',
      'start_time': 30.0,
      'end_time': 61.5,
      'source': 'sponsorblock',
      'status': 'active',
      'category': 'sponsor',
    },
  ];

  test('reads and saves the settings', () async {
    final sent = <http.Request>[];
    final service = serviceWith((request) async {
      sent.add(request);
      return http.Response('{"available": true, "enabled": true, "categories": ["sponsor", "intro"]}', 200);
    });

    final settings = await service.getSponsorBlockSettings(3);
    expect(settings.available && settings.enabled, isTrue);
    expect(settings.categories, ['sponsor', 'intro']);
    expect(sent.last.url.toString(), 'https://pods.example.com/api/data/sponsorblock_settings?user_id=3');

    await service.updateSponsorBlockSettings(3, true, ['intro']);
    expect(sent.last.method, 'POST');
    expect(sent.last.url.path, '/api/data/update_sponsorblock_settings');
    expect(jsonDecode(sent.last.body), {'user_id': 3, 'enabled': true, 'categories': ['intro']});
  });

  test('an older server without SponsorBlock throws, so the setting stays hidden', () {
    expect(serviceWith((_) async => http.Response('', 404)).getSponsorBlockSettings(3), throwsException);
  });

  test("a video's segments are asked for as a video's", () async {
    late http.Request sent;
    final service = serviceWith((request) async {
      sent = request;
      return http.Response(jsonEncode({'segments': segments, 'ad_audio': null, 'is_youtube': true}), 200);
    });
    final info = await service.getEpisodeSkipInfo(9, 3, isYoutube: true);
    expect(sent.url.queryParameters, {'episode_id': '9', 'user_id': '3', 'is_youtube': 'true'});
    expect(info.segments.single.isActiveAd, isTrue);
  });

  test("an older server's answer about an episode with the same number is dropped", () async {
    final service = serviceWith((_) async => http.Response(jsonEncode({'segments': segments, 'ad_audio': null}), 200));
    expect((await service.getEpisodeSkipInfo(9, 3, isYoutube: true)).segments, isEmpty);
    expect((await service.getEpisodeSkipInfo(9, 3)).segments, hasLength(1));
  });

  test('an ad that AI and SponsorBlock both know is skipped once', () {
    SkipSegment ad(double start, double end, String source, String status) =>
        SkipSegment(kind: 'ad', startTime: start, endTime: end, source: source, status: status);
    expect(
      SkipSegment.activeAdRanges([
        ad(60, 70, 'auto-ad', 'rejected'),
        ad(10, 20, 'auto-ad', 'active'),
        ad(9, 21.5, 'sponsorblock', 'active'),
        ad(21.8, 30, 'auto-ad', 'confirmed'),
        ad(80, 90, 'sponsorblock', 'active'),
      ]),
      [(start: 9.0, end: 30.0), (start: 80.0, end: 90.0)],
    );
  });

  test('the Shorts choice is only sent to a server that has it', () async {
    late Map<String, dynamic> body;
    final service = serviceWith((request) async {
      body = jsonDecode(request.body) as Map<String, dynamic>;
      return http.Response('{}', 200);
    });
    await service.updateYouTubeVideoFilter(5, 3, const YouTubeVideoFilter(minMinutes: 2));
    expect(body.containsKey('exclude_shorts'), isFalse);
    await service.updateYouTubeVideoFilter(5, 3, const YouTubeVideoFilter(excludeShorts: true));
    expect(body['exclude_shorts'], isTrue);
  });

  group('while playing', () {
    late MockAudioPlayerService audio;
    late _MockPinepodsService api;
    late PinepodsAudioService service;

    setUpAll(registerCommonFallbacks);

    setUp(() {
      audio = MockAudioPlayerService();
      api = _MockPinepodsService();
      final settingsBloc = _MockSettingsBloc();
      service = PinepodsAudioService(audio, api, settingsBloc);
      addTearDown(service.dispose);
      when(() => settingsBloc.currentSettings).thenReturn(AppSettings.sensibleDefaults()
          .copyWith(pinepodsUserId: 42, pinepodsServer: 'https://pods.example.com', pinepodsApiKey: 'key'));
      when(() => audio.findDownloadedEpisode(any())).thenAnswer((_) async => null);
      when(() => audio.playEpisode(
            episode: any(named: 'episode'),
            resume: any(named: 'resume'),
            playbackSpeed: any(named: 'playbackSpeed'),
          )).thenAnswer((_) async {});
      when(() => audio.applyEpisodeSkipSegments(
            silenceEnabled: any(named: 'silenceEnabled'),
            silenceRanges: any(named: 'silenceRanges'),
            adRanges: any(named: 'adRanges'),
          )).thenAnswer((_) async {});
      when(() => api.getPodcastIdFromEpisode(any(), any(), any())).thenAnswer((_) async => 7);
      when(() => api.fetchPodcasting2Data(any(), any())).thenAnswer((_) async => null);
      when(() => api.getPlayEpisodeDetails(any(), any(), any()))
          .thenAnswer((_) async => PlayEpisodeDetails(playbackSpeed: 1.0, startSkip: 0, endSkip: 0));
      when(() => api.getStreamUrl(any(), any(),
          isYoutube: any(named: 'isYoutube'), isLocal: any(named: 'isLocal'))).thenReturn('https://pods.example.com/api/data/stream/9');
      when(() => api.getSilenceTrim(any(), any()))
          .thenAnswer((_) async => const SilenceTrimSettings(enabled: false, threshold: 2));
      when(() => api.getEpisodeSkipInfo(any(), any(), isYoutube: true)).thenAnswer((_) async => const SkipInfo(
            segments: [SkipSegment(kind: 'ad', startTime: 30, endTime: 61.5, source: 'sponsorblock', status: 'active')],
          ));
    });

    test("a video's segments reach the player as ranges to skip", () async {
      final video = buildPinepodsEpisode(episodeId: 9, isYoutube: true);
      when(() => api.getEpisodeMetadata(any(), any(), isYoutube: any(named: 'isYoutube')))
          .thenAnswer((_) async => video);
      await service.playPinepodsEpisode(pinepodsEpisode: video);
      await pumpEventQueue();

      final ranges = verify(() => audio.applyEpisodeSkipSegments(
            silenceEnabled: false,
            silenceRanges: const [],
            adRanges: captureAny(named: 'adRanges'),
          )).captured.last;
      expect(ranges, [
        {'start': 30.0, 'end': 61.5}
      ]);
    });

    test('ranges that arrive once the video is no longer playing are dropped', () async {
      await service.refreshSkipSegments(9, 42, 7, isYoutube: true);
      verifyNever(() => audio.applyEpisodeSkipSegments(
            silenceEnabled: any(named: 'silenceEnabled'),
            silenceRanges: any(named: 'silenceRanges'),
            adRanges: any(named: 'adRanges'),
          ));
    });
  });
}
