// The Podcasts page: sorting by latest episode, favorites, new episode counts and grid sizes.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/podcasts.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:pinepods_mobile/ui/widgets/layout_selector.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_podcast_grid_tile.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_podcast_tile.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_grid_delegate.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

Map<String, Object?> pod(int id, String name, {String? newest, bool favorite = false, int? fresh, String category = 'News'}) => {
      'podcastid': id,
      'podcastname': name,
      'feedurl': 'https://example.com/$id',
      'categories': {'1': category},
      'is_favorite': favorite,
      'newest_episode_date': newest,
      'unplayed_count': 42,
      'new_count': fresh,
    };

void main() {
  late MobileSettingsService settings;
  late List<Map<String, Object?>> pods;

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    settings = (await MobileSettingsService.instance())!;
    // The service outlives a test, and so do its preferences.
    final prefs = await SharedPreferences.getInstance();
    await prefs.remove('podcasts_sort_direction');
    await prefs.remove('podcasts_favorites_only');
    settings
      ..pinepodsServer = 'https://pods.example.com'
      ..pinepodsApiKey = 'key'
      ..pinepodsUserId = 3
      ..layoutMode = 0;
    pods = [
      pod(1, 'Alpha', newest: '2026-01-01T08:00:00', fresh: 0),
      pod(2, 'Bravo', newest: '2026-03-01T08:00:00', favorite: true, fresh: 7),
      pod(3, 'Charlie', fresh: 250, category: 'Comedy'),
      pod(4, 'Delta', newest: '2026-02-01T08:00:00', favorite: true, category: 'Comedy'),
    ];
  });

  Future<void> pump(WidgetTester tester, {double width = 400, String? category, Widget? body}) async {
    tester.view.physicalSize = Size(width, 1200);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final service = PinepodsService(client: MockClient((_) async => http.Response(jsonEncode({'pods': pods}), 200)));
    await tester.pumpWidget(Provider<SettingsBloc>.value(
      value: SettingsBloc(settings),
      child: MaterialApp(
        theme: Themes.lightTheme().themeData,
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Scaffold(
          body: body ??
              CustomScrollView(slivers: [
                PinepodsPodcasts(key: UniqueKey(), service: service, initialCategory: category),
              ]),
        ),
      ),
    ));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
  }

  Future<void> tap(WidgetTester tester, Finder finder) async {
    await tester.tap(finder);
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
  }

  List<String> titles(WidgetTester tester) => [
        for (final t in tester.widgetList<PinepodsPodcastTile>(find.byType(PinepodsPodcastTile))) t.podcast.title,
      ];

  testWidgets('sorts by latest episode, undated last, and remembers it', (tester) async {
    await pump(tester);
    expect(titles(tester), ['Alpha', 'Bravo', 'Charlie', 'Delta']);

    await tap(tester, find.byIcon(PhosphorIconsRegular.sortAscending));
    await tap(tester, find.text('Latest episode'));
    expect(titles(tester), ['Bravo', 'Delta', 'Alpha', 'Charlie']);

    await pump(tester);
    expect(titles(tester), ['Bravo', 'Delta', 'Alpha', 'Charlie']);
  });

  testWidgets('the star shows only favorites, and is remembered', (tester) async {
    await pump(tester);
    await tap(tester, find.byTooltip('Favorites'));
    expect(titles(tester), ['Bravo', 'Delta']);

    await pump(tester);
    expect(titles(tester), ['Bravo', 'Delta']);

    await tap(tester, find.byTooltip('Favorites'));
    expect(titles(tester), hasLength(4));
  });

  testWidgets('favorites combine with a category', (tester) async {
    await pump(tester);
    await tap(tester, find.byTooltip('Favorites'));
    await tap(tester, find.text('Comedy'));
    expect(titles(tester), ['Delta']);
  });

  testWidgets('a category without favorites is not called empty', (tester) async {
    pods.add(pod(5, 'Echo', category: 'Arts'));
    await pump(tester);
    await tap(tester, find.byTooltip('Favorites'));
    await tap(tester, find.text('Arts'));
    expect(titles(tester), isEmpty);
    expect(find.text('No podcasts match your filters'), findsOneWidget);
  });

  testWidgets('a podcast starred on its page is there on coming back', (tester) async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool('podcasts_favorites_only', true);
    for (final (layout, tile) in [(0, PinepodsPodcastTile), (mediumGridLayout, PinepodsPodcastGridTile)]) {
      settings.layoutMode = layout;
      pods[0] = pod(1, 'Alpha');
      await pump(tester);
      expect(find.byType(tile), findsNWidgets(2));

      pods[0] = pod(1, 'Alpha', favorite: true);
      await tester.tap(find.byType(tile).first);
      // Back before the podcast's page is built: it needs the whole app around it.
      tester.state<NavigatorState>(find.byType(Navigator)).pop();
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));
      expect(find.byType(tile), findsNWidgets(3), reason: 'layout $layout');
    }
  });

  testWidgets('a category opened from elsewhere ignores the remembered star', (tester) async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setBool('podcasts_favorites_only', true);
    await pump(tester, category: 'Comedy');
    expect(titles(tester), ['Charlie', 'Delta']);
  });

  testWidgets('without favorites it says how to add one', (tester) async {
    pods = [pod(1, 'Alpha')];
    await pump(tester);
    await tap(tester, find.byTooltip('Favorites'));
    expect(find.text('No favorite podcasts'), findsOneWidget);

    await tap(tester, find.text('Clear filters'));
    expect(titles(tester), ['Alpha']);
  });

  testWidgets('new episode counts show in the list and the grid', (tester) async {
    for (final layout in [0, mediumGridLayout]) {
      settings.layoutMode = layout;
      await pump(tester);
      expect(find.text('7'), findsOneWidget);
      expect(find.text('99+'), findsOneWidget);
      expect(find.text('0'), findsNothing);
      expect(find.text('42'), findsNothing, reason: 'an older server, or all unplayed ones');
    }
  });

  testWidgets('a phone fits five, four or three covers to a row', (tester) async {
    pods = [for (var i = 0; i < 12; i++) pod(i, 'Podcast $i')];
    for (final width in [340.0, 400.0, 480.0]) {
      for (final (layout, count) in [(1, 5), (mediumGridLayout, 4), (2, 3)]) {
        settings.layoutMode = layout;
        await pump(tester, width: width);
        final tiles = find.byType(PinepodsPodcastGridTile);
        final top = tester.getTopLeft(tiles.first).dy;
        final inRow = tiles.evaluate().where((e) => (e.renderObject! as RenderBox).localToGlobal(Offset.zero).dy == top);
        expect(inRow, hasLength(count), reason: 'layout $layout at $width');
      }
    }
  });

  testWidgets('the medium grid can be chosen, also on a narrow phone', (tester) async {
    await pump(tester, width: 320, body: const LayoutSelectorWidget());
    expect(tester.takeException(), isNull);
    await tap(tester, find.bySemanticsLabel('Medium grid layout'));
    expect(settings.layoutMode, mediumGridLayout);
  });
}
