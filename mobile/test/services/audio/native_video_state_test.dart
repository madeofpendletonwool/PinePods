import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/factories.dart';
import '../../support/in_memory_repository.dart';

class MockSettings extends Mock implements SettingsService {}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  late NativeAudioPlayerService service;
  late MockStreamHandlerEventSink native;
  late List<MethodCall> calls;

  setUp(() async {
    final settings = MockSettings();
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
    calls = [];
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, (call) async {
      calls.add(call);
      return call.method == 'getPosition' ? 0 : null;
    });
    messenger.setMockStreamHandler(
      NativeAudioPlayerService.eventChannel,
      MockStreamHandler.inline(onListen: (_, events) => native = events),
    );
    service = NativeAudioPlayerService(repository: newInMemoryRepository(), settingsService: settings);
    await Future<void>.delayed(const Duration(milliseconds: 20));
  });

  tearDown(() async {
    await service.stop();
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, null);
    messenger.setMockStreamHandler(NativeAudioPlayerService.eventChannel, null);
  });

  Future<void> tracks({bool hasVideo = true}) async {
    native.success({'type': 'video', 'hasVideo': hasVideo, 'width': 1920, 'height': 1080, 'rotation': 0});
    await Future<void>.delayed(Duration.zero);
  }

  test('an episode has video once the player finds some', () async {
    await service.playEpisode(episode: buildEpisode(guid: 'video'));
    expect(service.videoState.value.hasVideo, isNull);
    await tracks();
    expect(service.videoState.value, const VideoState(hasVideo: true, width: 1920, height: 1080));
    expect(service.videoState.value.aspectRatio, closeTo(16 / 9, 0.001));
  });

  test('sound only is known too, and has no size', () async {
    await service.playEpisode(episode: buildEpisode(guid: 'audio'));
    await tracks(hasVideo: false);
    expect(service.videoState.value, const VideoState(hasVideo: false));
  });

  test('the next episode starts out unknown, a restart of the same one does not', () async {
    await service.playEpisode(episode: buildEpisode(guid: 'one'));
    await tracks();
    await service.playEpisode(episode: buildEpisode(guid: 'one'));
    expect(service.videoState.value.hasVideo, isTrue);
    await service.playEpisode(episode: buildEpisode(guid: 'two'));
    expect(service.videoState.value.hasVideo, isNull);
    await tracks();
    await service.stop();
    expect(service.videoState.value.hasVideo, isNull);
  });

  test('YouTube never has video', () async {
    await service.playEpisode(
      episode: buildEpisode(contentUrl: 'https://pods.example.com/api/data/stream/5?api_key=k&user_id=1&type=youtube'),
    );
    await tracks();
    expect(service.videoState.value.hasVideo, isFalse);
  });

  test('the player is told what a server download really is', () async {
    final episode = buildEpisode(contentUrl: 'https://pods.example.com/api/data/stream/5?api_key=k&user_id=1')
      ..link = 'https://cdn.example.com/ep.mp4';
    await service.playEpisode(episode: episode);
    expect(calls.lastWhere((c) => c.method == 'playEpisode').arguments['mimeType'], 'video/mp4');
    await service.playEpisode(episode: buildEpisode(guid: 'plain'));
    expect(calls.lastWhere((c) => c.method == 'playEpisode').arguments['mimeType'], isNull);
  });
}
