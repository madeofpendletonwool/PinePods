// The podcast page's button that hides everything between the action row and the episodes.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/pinepods_search.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_details.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../support/fakes.dart';

const _description = 'A show about lighthouses.';
const _preference = 'podcast_details_shown';

void main() {
  late SharedPreferences prefs;
  late MobileSettingsService settings;

  /// Whether the server says the podcast is followed, and what it waits for first.
  late bool followed;
  Completer<void>? serverHolds;

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    settings = (await MobileSettingsService.instance())!;
    // The service outlives a test, and so do its preferences.
    prefs = await SharedPreferences.getInstance();
    await prefs.remove(_preference);
    settings
      ..pinepodsServer = 'https://pods.example.com'
      ..pinepodsApiKey = 'key'
      ..pinepodsUserId = 3;
    followed = true;
    serverHolds = null;
  });

  Future<http.Response> answer(http.Request request) async {
    http.Response ok(Object body) => http.Response(jsonEncode(body), 200);
    final path = request.url.path;
    if (path.endsWith('/check_podcast')) {
      await serverHolds?.future;
      return ok({'exists': followed});
    }
    if (path.endsWith('/add_podcast')) return ok({'success': true, 'podcast_id': 7});
    if (path.endsWith('/podcast_episodes')) {
      return ok({
        'episodes': [
          for (var i = 1; i <= 40; i++)
            {
              'podcastname': 'Beacons',
              'episodetitle': 'Episode $i',
              'episodepubdate': DateTime(2026, 3).subtract(Duration(days: i)).toIso8601String(),
              'episodedescription': '',
              'episodeartwork': '',
              'episodeurl': 'https://example.com/$i.mp3',
              'episodeduration': 60,
              'episodeid': i,
              'podcastid': 7,
            }
        ],
      });
    }
    return http.Response('{}', 404);
  }

  void testPage(String name, Future<void> Function(WidgetTester tester) body) => testWidgets(
        name,
        (tester) => http.runWithClient(() async {
          await body(tester);
          // Ends the timers.
          await tester.pumpWidget(const SizedBox());
          await tester.pump(const Duration(seconds: 20));
        }, () => MockClient(answer)),
      );

  Future<void> settle(WidgetTester tester) async {
    for (var i = 0; i < 8; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }
  }

  /// Only the page's first frame.
  Future<void> open(WidgetTester tester, {bool following = true, int id = 7}) async {
    tester.view.physicalSize = const Size(420, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MultiProvider(
      key: UniqueKey(),
      providers: [
        Provider<SettingsBloc>.value(value: SettingsBloc(settings)),
        Provider<AudioBloc>.value(value: AudioBloc(audioPlayerService: MockAudioPlayerService())),
      ],
      child: MaterialApp(
        theme: Themes.lightTheme().themeData,
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: PinepodsPodcastDetails(
          isFollowing: following,
          podcast: UnifiedPinepodsPodcast(
            id: id,
            indexId: 0,
            title: 'Beacons',
            url: 'https://example.com/feed',
            originalUrl: 'https://example.com/feed',
            link: '',
            description: _description,
            author: 'Keeper',
            ownerName: '',
            image: '',
            artwork: '',
            lastUpdateTime: 0,
            categories: const {'1': 'Seaside'},
            explicit: false,
            episodeCount: 40,
          ),
        ),
      ),
    ));
  }

  Future<void> press(WidgetTester tester, String tooltip) async {
    await tester.tap(find.byTooltip(tooltip));
    await settle(tester);
  }

  void expectActionRow() {
    expect(find.text('Play latest'), findsOneWidget);
    expect(find.byTooltip('Podcast options'), findsOneWidget);
    expect(find.text('Keeper'), findsOneWidget);
  }

  double topOfList(WidgetTester tester) => tester.getTopLeft(find.text('Episode 1')).dy;

  testPage('the details show until they are hidden, and the action row always does', (tester) async {
    await open(tester);
    await settle(tester);
    expect(find.text(_description), findsOneWidget);
    expect(find.widgetWithText(FilterPill, 'Seaside'), findsOneWidget);
    expect(find.byType(NotesSection), findsOneWidget);
    expect(find.byIcon(PhosphorIconsFill.info), findsOneWidget);
    expectActionRow();
    final before = topOfList(tester);

    await press(tester, 'Hide details');
    expect(find.text(_description), findsNothing);
    expect(find.widgetWithText(FilterPill, 'Seaside'), findsNothing);
    expect(find.byType(NotesSection), findsNothing);
    expect(find.byTooltip('Hide details'), findsNothing);
    expect(find.byIcon(PhosphorIconsRegular.info), findsOneWidget);
    expectActionRow();
    expect(topOfList(tester), lessThan(before - 50));

    await press(tester, 'Show details');
    expect(find.text(_description), findsOneWidget);
    expect(find.byTooltip('Hide details'), findsOneWidget);
    expect(topOfList(tester), before);
  });

  testPage('the choice holds on the next page, without showing the details first', (tester) async {
    await open(tester);
    await settle(tester);
    await press(tester, 'Hide details');
    expect(prefs.getBool(_preference), isFalse);

    await open(tester);
    for (var i = 0; i < 20; i++) {
      expect(find.text(_description), findsNothing);
      await tester.pump(const Duration(milliseconds: 16));
    }
    await settle(tester);
    expect(find.byTooltip('Show details'), findsOneWidget);
    expect(find.byType(NotesSection, skipOffstage: false), findsNothing, reason: 'nothing to load while hidden');
    expectActionRow();
  });

  testPage('hidden details keep their state, and cannot be focused or read out', (tester) async {
    final semantics = tester.ensureSemantics();
    await open(tester);
    await settle(tester);
    final notes = tester.state(find.byType(NotesSection));
    expect(find.bySemanticsLabel(RegExp('lighthouses')), findsOneWidget);
    /// Whether any control in the notes takes the focus when asked to.
    Future<bool> takesFocus() async {
      final nodes = FocusManager.instance.rootScope.descendants
          .where((node) => node.context?.findAncestorWidgetOfExactType<NotesSection>() != null)
          .toList();
      expect(nodes, isNotEmpty);
      for (final node in nodes) {
        node.requestFocus();
        await tester.pump();
        if (node.hasFocus) return true;
      }
      return false;
    }

    expect(await takesFocus(), isTrue);

    await press(tester, 'Hide details');
    expect(find.bySemanticsLabel(RegExp('lighthouses')), findsNothing);
    expect(await takesFocus(), isFalse);

    await press(tester, 'Show details');
    expect(tester.state(find.byType(NotesSection)), same(notes));
    semantics.dispose();
  });

  testPage('pressed further down, it goes to the top', (tester) async {
    await open(tester);
    await settle(tester);
    await tester.drag(find.byType(CustomScrollView), const Offset(0, -1500));
    await settle(tester);
    expect(find.text('Keeper').hitTestable(), findsNothing);

    await press(tester, 'Hide details');
    expect(find.text('Keeper').hitTestable(), findsOneWidget);
    expect(find.text('Episode 1').hitTestable(), findsOneWidget);
    expect(find.text(_description), findsNothing);
  });

  testPage('a podcast that is not followed shows its details and has no button', (tester) async {
    await prefs.setBool(_preference, false);
    followed = false;
    await open(tester, following: false);
    await settle(tester);
    expect(find.text(_description), findsOneWidget);
    expect(find.byTooltip('Show details'), findsNothing);
    expect(find.byTooltip('Hide details'), findsNothing);
  });

  testPage('a podcast that turns out to be followed does not show hidden details first', (tester) async {
    await prefs.setBool(_preference, false);
    serverHolds = Completer<void>();
    await open(tester, following: false);
    await settle(tester);
    expect(find.text(_description), findsNothing);

    serverHolds!.complete();
    await settle(tester);
    expect(find.text(_description), findsNothing);
    expect(find.byTooltip('Show details'), findsOneWidget);
  });

  testPage('following applies the remembered choice', (tester) async {
    await prefs.setBool(_preference, false);
    followed = false;
    await open(tester, following: false);
    await settle(tester);
    expect(find.text(_description), findsOneWidget);

    await tester.tap(find.widgetWithText(FilledButton, 'Follow'));
    await settle(tester);
    expect(find.byTooltip('Show details'), findsOneWidget);
    expect(find.text(_description), findsNothing);
    await press(tester, 'Show details');
    expect(find.text(_description), findsOneWidget);
  });
}
