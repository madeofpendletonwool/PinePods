import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/ui/podcast/now_playing.dart';
import 'package:pinepods_mobile/ui/podcast/player_picture.dart';
import 'package:provider/provider.dart';
import 'package:rxdart/rxdart.dart';

import '../support/factories.dart';
import '../support/fakes.dart';

class MockSettingsBloc extends Mock implements SettingsBloc {}

const _wide = VideoState(hasVideo: true, width: 1920, height: 1080);

void main() {
  late BehaviorSubject<VideoState> video;
  late BehaviorSubject<AudioState> state;
  late AudioBloc bloc;
  late List<String> native;
  late List<MethodCall> system;

  setUp(() {
    video = BehaviorSubject.seeded(_wide);
    state = BehaviorSubject.seeded(AudioState.playing);
    final audio = MockAudioPlayerService();
    when(() => audio.videoState).thenAnswer((_) => video);
    when(() => audio.playingState).thenAnswer((_) => state);
    when(() => audio.episodeEvent).thenAnswer((_) => BehaviorSubject<Episode?>.seeded(buildEpisode()));
    when(() => audio.playbackSpeed).thenAnswer((_) => BehaviorSubject.seeded(1.0));
    when(() => audio.playbackError).thenAnswer((_) => const Stream<int>.empty());
    when(() => audio.sleepStream).thenAnswer((_) => const Stream<Sleep>.empty());
    when(() => audio.playPosition).thenAnswer((_) => BehaviorSubject.seeded(PositionState(
        position: const Duration(minutes: 1), length: const Duration(minutes: 10), percentage: 10)));
    bloc = AudioBloc(audioPlayerService: audio);

    native = [];
    system = [];
    final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(NativeAudioPlayerService.platform, (call) async {
      native.add(call.method);
      return call.method == 'attachVideo' ? {'textureId': 7, 'turnsFrames': false} : null;
    });
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      system.add(call);
      return null;
    });
  });

  Future<void> open(WidgetTester tester) async {
    tester.view.physicalSize = const Size(1800, 3200);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final settings = MockSettingsBloc();
    when(() => settings.currentSettings).thenReturn(AppSettings.sensibleDefaults());
    await tester.pumpWidget(MultiProvider(
      providers: [Provider<AudioBloc>.value(value: bloc), Provider<SettingsBloc>.value(value: settings)],
      child: MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        home: Builder(
          builder: (context) => TextButton(onPressed: () => showNowPlaying(context), child: const Text('open')),
        ),
      ),
    ));
    await tester.tap(find.text('open'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
  }

  Future<void> close(WidgetTester tester) async {
    await tester.pumpWidget(const SizedBox());
    await tester.pump(const Duration(seconds: 1));
  }

  List<Object?> orientations() =>
      system.lastWhere((c) => c.method == 'SystemChrome.setPreferredOrientations').arguments as List<Object?>;

  testWidgets('shows the video in place of the artwork, and full screen', (tester) async {
    await open(tester);
    expect(find.byType(PlayerPicture), findsOneWidget);
    expect(native, contains('attachVideo'));
    final size = tester.getSize(find.byType(PlayerPicture));
    expect(size.width / size.height, closeTo(16 / 9, 0.01));

    await tester.tap(find.byTooltip('Full screen'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('Exit full screen'), findsOneWidget);
    expect(orientations(), ['DeviceOrientation.landscapeLeft', 'DeviceOrientation.landscapeRight']);

    // The system back gesture.
    await tester.binding.handlePopRoute();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('Exit full screen'), findsNothing);
    expect(find.byType(PlayerPicture), findsOneWidget);
    expect(orientations(), isEmpty);
    // One texture throughout: the picture never went away.
    expect(native.where((m) => m == 'attachVideo'), hasLength(1));
    expect(native, isNot(contains('detachVideo')));
    await close(tester);
    expect(native.last, 'detachVideo');
  });

  testWidgets('audio episodes show their artwork and never touch the video side', (tester) async {
    video.add(const VideoState(hasVideo: false));
    await open(tester);
    expect(find.byType(PlayerPicture), findsNothing);
    expect(native, isNot(contains('attachVideo')));
    await close(tester);
  });

  testWidgets('full screen waits for the next episode and closes when it is audio', (tester) async {
    await open(tester);
    await tester.tap(find.byTooltip('Full screen'));
    await tester.pump(const Duration(milliseconds: 50));
    video.add(const VideoState.unknown());
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('Exit full screen'), findsOneWidget);
    video.add(const VideoState(hasVideo: false));
    await tester.pump(const Duration(milliseconds: 50));
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.byTooltip('Exit full screen'), findsNothing);
    expect(find.byType(NowPlaying), findsOneWidget);
    await close(tester);
  });

  testWidgets('stopping closes full screen and the player', (tester) async {
    await open(tester);
    await tester.tap(find.byTooltip('Full screen'));
    await tester.pump(const Duration(milliseconds: 50));
    state.add(AudioState.stopped);
    await tester.pump(const Duration(milliseconds: 50));
    await tester.pump(const Duration(seconds: 1));
    await tester.pump(const Duration(seconds: 1));
    expect(find.byType(NowPlaying), findsNothing);
    expect(find.text('open'), findsOneWidget);
    await close(tester);
  });

  testWidgets('iOS stays upright after full screen until the phone is turned', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    final turned = Completer<bool>();
    tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(NativeAudioPlayerService.platform,
        (call) async => call.method == 'waitForTurn' ? await turned.future : null);
    await open(tester);
    await tester.tap(find.byTooltip('Full screen'));
    await tester.pump(const Duration(milliseconds: 50));
    await tester.binding.handlePopRoute();
    await tester.pump(const Duration(milliseconds: 50));
    await tester.pump(const Duration(seconds: 5));
    expect(orientations(), ['DeviceOrientation.portraitUp']);
    turned.complete(true);
    await tester.pump();
    expect(orientations(), isEmpty);
    await close(tester);
    debugDefaultTargetPlatformOverride = null;
  });

  testWidgets('iOS uses its own view', (tester) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.iOS;
    await tester.pumpWidget(const Directionality(
      textDirection: TextDirection.ltr,
      child: Center(child: PlayerPicture(video: _wide)),
    ));
    expect(find.byType(UiKitView), findsOneWidget);
    expect(native, isNot(contains('attachVideo')));
    debugDefaultTargetPlatformOverride = null;
  });

  testWidgets('controls hide by themselves unless held, and a tap brings them back', (tester) async {
    Future<void> show({bool hold = false}) => tester.pumpWidget(MaterialApp(
          home: AutoHidingControls(hold: hold, controls: const Center(child: Text('controls')), child: const SizedBox.expand()),
        ));
    double opacity() => tester.widget<AnimatedOpacity>(find.byType(AnimatedOpacity)).opacity;

    await show();
    expect(opacity(), 1);
    await tester.pump(const Duration(seconds: 4));
    expect(opacity(), 0);
    await tester.tapAt(const Offset(50, 50));
    await tester.pump();
    expect(opacity(), 1);
    // A finger on them, e.g. dragging the scrub bar.
    final finger = await tester.startGesture(tester.getCenter(find.text('controls')));
    await tester.pump(const Duration(seconds: 10));
    expect(opacity(), 1);
    await finger.moveBy(const Offset(60, 0));
    await finger.up();
    await tester.pump(const Duration(seconds: 4));
    expect(opacity(), 0);
    // Paused.
    await show(hold: true);
    await tester.pump(const Duration(seconds: 10));
    expect(opacity(), 1);
    await show();
    await tester.pump(const Duration(seconds: 4));
    expect(opacity(), 0);
    await tester.pumpAndSettle();
  });
}
