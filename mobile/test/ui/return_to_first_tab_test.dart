// The app goes back to its first tab after the time chosen in the navigation settings, and a
// tap on the widget or the playback notification opens the player on top of that.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/episode_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/ui/pager_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/navigation/navigation_route_observer.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/network/connectivity_service.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/podcast/podcast_service.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:pinepods_mobile/ui/pinepods/search.dart';
import 'package:pinepods_mobile/ui/pinepods_podcast_app.dart';
import 'package:pinepods_mobile/ui/podcast/now_playing.dart';
import 'package:pinepods_mobile/ui/settings/settings.dart';
import 'package:pinepods_mobile/ui/tab_navigator.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:provider/provider.dart';
import 'package:rxdart/rxdart.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../support/factories.dart';
import '../support/fakes.dart';

class _MockRepository extends Mock implements Repository {}

class _MockDownloadService extends Mock implements DownloadService {}

const _links = 'com.llfbandit.app_links/events';
const _openPlayer = 'com.pinepods/open_player';

void main() {
  late MobileSettingsService service;
  late SettingsBloc settings;
  late PagerBloc pager;
  late DateTime now;

  late MockAudioPlayerService audio;
  late BehaviorSubject<AudioState> playing;
  late BehaviorSubject<Episode?> episode;

  /// A tap that started the app, which Android hands over once.
  late bool startedByTap;

  late bool serverUp;

  /// Set to keep the server from answering until it completes.
  Completer<void>? serverHolds;

  setUpAll(registerCommonFallbacks);

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    service = (await MobileSettingsService.instance())!;
    // The service outlives a test, and so do its preferences.
    service
      ..pinepodsServer = 'https://pods.example.com'
      ..pinepodsApiKey = 'key'
      ..pinepodsUserId = 3
      ..bottomBarOrder = defaultBottomBarOrder
      ..bottomBarHidden = defaultBottomBarHidden
      ..returnToFirstTabMinutes = 30;
    now = DateTime(2026, 5, 1, 12);
    playing = BehaviorSubject.seeded(AudioState.none);
    episode = BehaviorSubject.seeded(null);
    startedByTap = false;
    serverUp = true;
    serverHolds = null;
  });

  Future<http.Response> answer(http.Request request) async {
    if (!request.url.path.endsWith('/pinepods_check')) return http.Response('{}', 404);
    await serverHolds?.future;
    if (!serverUp) throw http.ClientException('no route');
    return http.Response(jsonEncode({'pinepods_instance': true}), 200);
  }

  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 8; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  Future<void> pump(WidgetTester tester) async {
    tester.view.physicalSize = const Size(420, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);

    final messenger = tester.binding.defaultBinaryMessenger;
    void mock(String channel, Object? Function(MethodCall call) reply) {
      messenger.setMockMethodCallHandler(MethodChannel(channel), (call) async => reply(call));
      addTearDown(() => messenger.setMockMethodCallHandler(MethodChannel(channel), null));
    }

    mock('com.llfbandit.app_links/messages', (_) => null);
    mock(_links, (_) => null);
    mock('dev.fluttercommunity.plus/connectivity', (_) => ['wifi']);
    mock('dev.fluttercommunity.plus/connectivity_status', (_) => null);
    mock(_openPlayer, (_) {
      final tapped = startedByTap;
      startedByTap = false;
      return tapped;
    });

    audio = MockAudioPlayerService();
    when(() => audio.suspend()).thenAnswer((_) async {});
    when(() => audio.resume()).thenAnswer((_) async => null);
    when(() => audio.playingState).thenAnswer((_) => playing);
    when(() => audio.episodeEvent).thenAnswer((_) => episode);
    when(() => audio.playbackSpeed).thenAnswer((_) => BehaviorSubject.seeded(1.0));
    when(() => audio.playbackError).thenAnswer((_) => const Stream<int>.empty());
    when(() => audio.sleepStream).thenAnswer((_) => const Stream<Sleep>.empty());
    when(() => audio.playPosition).thenAnswer((_) => BehaviorSubject.seeded(PositionState(
        position: const Duration(minutes: 1), length: const Duration(minutes: 10), percentage: 10)));
    final podcasts = MockPodcastService();
    final repository = _MockRepository();
    when(repository.getPendingActions).thenAnswer((_) async => []);
    when(() => podcasts.repository).thenReturn(repository);
    when(podcasts.loadDownloads).thenAnswer((_) async => []);
    when(() => podcasts.episodeListener).thenAnswer((_) => const Stream.empty());
    settings = SettingsBloc(service);
    pager = PagerBloc();
    await tester.pumpWidget(MultiProvider(
      providers: [
        Provider<SettingsBloc>.value(value: settings),
        Provider<PagerBloc>.value(value: pager),
        Provider<AudioPlayerService>.value(value: audio),
        Provider<PodcastService>.value(value: podcasts),
        Provider<AudioBloc>.value(value: AudioBloc(audioPlayerService: audio)),
        Provider<EpisodeBloc>.value(value: EpisodeBloc(podcastService: podcasts, audioPlayerService: audio)),
        Provider<PodcastBloc>.value(
          value: PodcastBloc(
            podcastService: podcasts,
            audioPlayerService: audio,
            downloadService: _MockDownloadService(),
            settingsService: service,
          ),
        ),
        ChangeNotifierProvider<ConnectivityService>.value(value: ConnectivityService.instance),
      ],
      child: MaterialApp(
        theme: Themes.lightTheme().themeData,
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        navigatorObservers: [NavigationRouteObserver()],
        home: PinepodsHomePage(clock: () => now),
      ),
    ));
    await settle(tester);
  }

  void testApp(String name, Future<void> Function(WidgetTester tester) body) => testWidgets(
        name,
        (tester) => http.runWithClient(() async {
          await pump(tester);
          await body(tester);
          // Ends the timers.
          await tester.pumpWidget(const SizedBox());
          await tester.pump(const Duration(seconds: 30));
        }, () => MockClient(answer)),
      );

  void go(WidgetTester tester, List<AppLifecycleState> states) =>
      states.forEach(tester.binding.handleAppLifecycleStateChanged);

  void leave(WidgetTester tester) =>
      go(tester, const [AppLifecycleState.inactive, AppLifecycleState.hidden, AppLifecycleState.paused]);

  Future<void> comeBack(WidgetTester tester) async {
    go(tester, const [AppLifecycleState.hidden, AppLifecycleState.inactive, AppLifecycleState.resumed]);
    await settle(tester);
  }

  Future<void> away(WidgetTester tester, Duration time) async {
    leave(tester);
    now = now.add(time);
    await comeBack(tester);
  }

  int tabOf(String page) => settings.currentSettings.bottomBarPages.indexOf(page);

  Future<void> openTab(WidgetTester tester, String page) async {
    pager.changePage(tabOf(page));
    await settle(tester);
  }

  void pushOnTab() => unawaited(tabNavigatorKey.currentState!.push(
        MaterialPageRoute<void>(builder: (_) => const Scaffold(body: Text('a podcast'))),
      ));

  testApp('goes to the first tab and closes the page on top', (tester) async {
    await openTab(tester, 'Inbox');
    pushOnTab();
    await settle(tester);
    expect(find.text('a podcast'), findsOneWidget);

    await away(tester, const Duration(minutes: 31));
    expect(pager.page.value, 0);
    expect(find.text('a podcast'), findsNothing);
  });

  testApp('closes the page on top of the first tab too', (tester) async {
    pushOnTab();
    await settle(tester);
    await away(tester, const Duration(minutes: 31));
    expect(find.text('a podcast'), findsNothing);
  });

  testApp('stays after a shorter time, and counts each absence by itself', (tester) async {
    await openTab(tester, 'Inbox');
    await away(tester, const Duration(minutes: 20));
    await away(tester, const Duration(minutes: 20));
    expect(pager.page.value, tabOf('Inbox'));
  });

  testApp('stays when it is off', (tester) async {
    settings.setReturnToFirstTabMinutes(0);
    await openTab(tester, 'Inbox');
    await away(tester, const Duration(days: 2));
    expect(pager.page.value, tabOf('Inbox'));
  });

  testApp('the notification shade is not leaving the app', (tester) async {
    await openTab(tester, 'Inbox');
    go(tester, const [AppLifecycleState.inactive]);
    now = now.add(const Duration(hours: 2));
    go(tester, const [AppLifecycleState.resumed]);
    await settle(tester);
    expect(pager.page.value, tabOf('Inbox'));
  });

  group('stays with', () {
    Future<void> expectStays(WidgetTester tester, Finder open) async {
      expect(open, findsOneWidget);
      final tab = pager.page.value;
      expect(tab, isNot(0));
      await away(tester, const Duration(hours: 5));
      expect(open, findsOneWidget);
      expect(pager.page.value, tab);
    }

    testApp('the player', (tester) async {
      await openTab(tester, 'Inbox');
      unawaited(showNowPlaying(tabNavigatorKey.currentContext!));
      await settle(tester);
      await expectStays(tester, find.byType(NowPlaying));
    });

    testApp('settings', (tester) async {
      await openTab(tester, 'Inbox');
      await tester.tap(find.byType(PopupMenuButton<String>).first);
      await settle(tester);
      await tester.tap(find.text('Settings'));
      await settle(tester);
      await expectStays(tester, find.byType(Settings));
    });

    testApp('search', (tester) async {
      await openTab(tester, 'Inbox');
      ServerFeatures.current.value = const ServerFeatures(search: true);
      addTearDown(() => ServerFeatures.current.value = const ServerFeatures());
      await tester.pump();
      await tester.tap(find.byTooltip('Search for new podcasts'));
      await settle(tester);
      // Not because of the keyboard.
      FocusManager.instance.primaryFocus?.unfocus();
      await settle(tester);
      await expectStays(tester, find.byType(PinepodsSearch));
    });

    testApp('a dialog', (tester) async {
      await openTab(tester, 'Inbox');
      unawaited(showDialog<void>(
        context: tabNavigatorKey.currentContext!,
        builder: (_) => const AlertDialog(content: Text('sure?')),
      ));
      await settle(tester);
      await expectStays(tester, find.text('sure?'));
    });

    testApp('a sheet on the tab', (tester) async {
      await openTab(tester, 'Inbox');
      unawaited(showModalBottomSheet<void>(
        context: tabNavigatorKey.currentContext!,
        builder: (_) => const Text('layout'),
      ));
      await settle(tester);
      await expectStays(tester, find.text('layout'));
    });

    testApp('a text field that has the focus', (tester) async {
      await openTab(tester, 'Search');
      await tester.tap(find.byType(TextField).first);
      await settle(tester);
      await expectStays(tester, find.byType(TextField));
    });

    testApp('the page a link asked for', (tester) async {
      await openTab(tester, 'Inbox');
      leave(tester);
      now = now.add(const Duration(hours: 5));
      go(tester, const [AppLifecycleState.hidden, AppLifecycleState.inactive]);
      unawaited(tester.binding.defaultBinaryMessenger.handlePlatformMessage(
        _links,
        const StandardMethodCodec().encodeSuccessEnvelope('pinepods://example'),
        (_) {},
      ));
      await tester.pump();
      go(tester, const [AppLifecycleState.resumed]);
      await settle(tester);
      expect(pager.page.value, tabOf('Inbox'));

      // Only that once.
      await away(tester, const Duration(hours: 5));
      expect(pager.page.value, 0);
    });
  });

  group('a tap on the widget', () {
    final player = find.byType(NowPlaying);

    setUp(() {
      playing.add(AudioState.pausing);
      episode.add(buildEpisode());
    });

    Future<void> tap(WidgetTester tester) => tester.binding.defaultBinaryMessenger.handlePlatformMessage(
          _openPlayer,
          const StandardMethodCodec().encodeMethodCall(const MethodCall('openPlayer')),
          (_) {},
        );

    /// Android delivers the tap before the app is in front again.
    Future<void> tapAfter(WidgetTester tester, Duration time) async {
      leave(tester);
      now = now.add(time);
      await tap(tester);
      await comeBack(tester);
    }

    Future<void> closePlayer(WidgetTester tester) async {
      Navigator.of(tester.element(player)).pop();
      await settle(tester);
      expect(player, findsNothing);
    }

    testApp('opens the player, once, and leaves playback alone', (tester) async {
      await tapAfter(tester, const Duration(minutes: 1));
      expect(player, findsOneWidget);
      expect(find.text('Some Episode'), findsWidgets);

      await tap(tester);
      await tapAfter(tester, const Duration(minutes: 1));
      expect(player, findsOneWidget);
      await closePlayer(tester);

      // That tap is dealt with.
      await away(tester, const Duration(minutes: 1));
      expect(player, findsNothing);

      verifyNever(() => audio.play());
      verifyNever(() => audio.pause());
      verifyNever(() => audio.stop());
      verifyNever(() => audio.seek(position: any(named: 'position')));
      verifyNever(() => audio.playEpisode(episode: any(named: 'episode'), resume: any(named: 'resume')));
    });

    testApp('works with the app still in front', (tester) async {
      await tap(tester);
      await tap(tester);
      await settle(tester);
      expect(player, findsOneWidget);
    });

    testApp('stays clear of a status bar that is only known later', (tester) async {
      await tap(tester);
      await settle(tester);
      final before = tester.getTopLeft(find.text('Some Podcast')).dy;
      tester.view.padding = const FakeViewPadding(top: 40);
      await settle(tester);
      expect(tester.getTopLeft(find.text('Some Podcast')).dy, before + 40);
    });

    testApp('opens nothing when nothing is loaded', (tester) async {
      // Stopped: the last episode is still known, but not loaded.
      playing.add(AudioState.stopped);
      await tapAfter(tester, const Duration(minutes: 1));
      expect(player, findsNothing);

      playing.add(AudioState.none);
      episode.add(null);
      await tapAfter(tester, const Duration(minutes: 1));
      expect(player, findsNothing);

      // Nor later, by itself.
      episode.add(buildEpisode());
      playing.add(AudioState.playing);
      await settle(tester);
      expect(player, findsNothing);
    });

    testApp('has the first tab underneath after the set time', (tester) async {
      await openTab(tester, 'Inbox');
      pushOnTab();
      await settle(tester);
      await tapAfter(tester, const Duration(minutes: 31));
      expect(player, findsOneWidget);
      expect(pager.page.value, 0);
      await closePlayer(tester);
      expect(find.text('a podcast'), findsNothing);
      expect(pager.page.value, 0);
    });

    testApp('has the same page underneath after a shorter time', (tester) async {
      await openTab(tester, 'Inbox');
      pushOnTab();
      await settle(tester);
      await tapAfter(tester, const Duration(minutes: 20));
      await closePlayer(tester);
      expect(find.text('a podcast'), findsOneWidget);
      expect(pager.page.value, tabOf('Inbox'));
    });

    testApp('has Downloads underneath once the server turns out to be gone', (tester) async {
      await openTab(tester, 'Inbox');
      serverUp = false;
      serverHolds = Completer<void>();
      await tapAfter(tester, const Duration(hours: 1));
      expect(pager.page.value, 0);
      serverHolds!.complete();
      await settle(tester);
      expect(player, findsOneWidget);
      expect(pager.page.value, tabOf('Downloads'));
    });

    testApp('keeps a dialog, and its tab, underneath', (tester) async {
      await openTab(tester, 'Inbox');
      unawaited(showDialog<void>(
        context: tabNavigatorKey.currentContext!,
        builder: (_) => const AlertDialog(content: Text('sure?')),
      ));
      await settle(tester);
      await tapAfter(tester, const Duration(hours: 5));
      expect(player, findsOneWidget);
      await closePlayer(tester);
      expect(find.text('sure?'), findsOneWidget);
      expect(pager.page.value, tabOf('Inbox'));
    });

    testApp('stays with a player that was open already, and what is on top of it', (tester) async {
      await openTab(tester, 'Inbox');
      await tap(tester);
      await settle(tester);
      unawaited(showDialog<void>(
        context: tester.element(player),
        builder: (_) => const AlertDialog(content: Text('speed')),
      ));
      await settle(tester);
      await tapAfter(tester, const Duration(hours: 5));
      expect(player, findsOneWidget);
      expect(find.text('speed'), findsOneWidget);
      expect(pager.page.value, tabOf('Inbox'));
    });

    testApp('is forgotten when the app is left again first', (tester) async {
      leave(tester);
      await tap(tester);
      go(tester, const [AppLifecycleState.hidden, AppLifecycleState.inactive, AppLifecycleState.resumed]);
      leave(tester);
      await settle(tester);
      await comeBack(tester);
      expect(player, findsNothing);
    });

    testWidgets('that started the app opens the player, once', (tester) async {
      startedByTap = true;
      await http.runWithClient(() async {
        await pump(tester);
        expect(player, findsOneWidget);
        await closePlayer(tester);

        // The page is built anew, after a new login say.
        await tester.pumpWidget(const SizedBox());
        await tap(tester);
        await pump(tester);
        expect(player, findsNothing);
        await tester.pumpWidget(const SizedBox());
        await tester.pump(const Duration(seconds: 30));
      }, () => MockClient(answer));
    });
  });

  group('without the server', () {
    testApp('it opens Downloads', (tester) async {
      await openTab(tester, 'Inbox');
      serverUp = false;
      unawaited(ConnectivityService.instance.refresh());
      await settle(tester);
      await away(tester, const Duration(hours: 1));
      expect(pager.page.value, tabOf('Downloads'));
    });

    testApp('it opens the first tab when Downloads is not in the bar', (tester) async {
      settings.setBottomBar(defaultBottomBarOrder, ['Downloads']);
      await openTab(tester, 'Inbox');
      serverUp = false;
      await away(tester, const Duration(hours: 1));
      expect(ConnectivityService.instance.isOffline, isTrue);
      expect(pager.page.value, 0);
    });

    testApp('it moves on to Downloads once that turns out', (tester) async {
      await openTab(tester, 'Inbox');
      serverUp = false;
      serverHolds = Completer<void>();
      await away(tester, const Duration(hours: 1));
      expect(pager.page.value, 0, reason: 'it does not wait for the server');
      serverHolds!.complete();
      await settle(tester);
      expect(pager.page.value, tabOf('Downloads'));
    });

    testApp('it leaves someone who touched the screen alone', (tester) async {
      await openTab(tester, 'Inbox');
      serverUp = false;
      serverHolds = Completer<void>();
      await away(tester, const Duration(hours: 1));
      await tester.tapAt(const Offset(200, 400));
      serverHolds!.complete();
      await settle(tester);
      expect(ConnectivityService.instance.isOffline, isTrue);
      expect(pager.page.value, 0);
    });

    testApp('it goes to the first tab when the server is back', (tester) async {
      await openTab(tester, 'Inbox');
      serverUp = false;
      unawaited(ConnectivityService.instance.refresh());
      await settle(tester);
      serverUp = true;
      await away(tester, const Duration(hours: 1));
      expect(pager.page.value, 0);
    });
  });
}
