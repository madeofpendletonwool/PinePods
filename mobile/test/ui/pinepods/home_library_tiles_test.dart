// The Saved, Downloaded and Queue tiles on Home: each opens its page on top, with a way back.

import 'dart:convert';

import 'package:flutter/material.dart';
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
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/state/bloc_state.dart';
import 'package:pinepods_mobile/ui/pinepods/downloads.dart';
import 'package:pinepods_mobile/ui/pinepods/home.dart';
import 'package:pinepods_mobile/ui/pinepods/queue.dart';
import 'package:pinepods_mobile/ui/pinepods/saved.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../support/fakes.dart';

class _MockSettingsBloc extends Mock implements SettingsBloc {}

class _MockAudioBloc extends Mock implements AudioBloc {}

class _MockEpisodeBloc extends Mock implements EpisodeBloc {}

class _MockPodcastBloc extends Mock implements PodcastBloc {}

class _MockRepository extends Mock implements Repository {}

void main() {
  late PagerBloc pager;
  late Map<String, int> counts;

  setUp(() {
    SharedPreferences.setMockInitialValues({});
    counts = {'saved_count': 11, 'downloaded_count': 22, 'queue_count': 33};
  });

  Future<http.Response> server(http.Request request) async => http.Response(
      jsonEncode(request.url.path == '/api/data/home_overview' ? counts : <String, dynamic>{}), 200);

  /// Home with all three pages in the bottom bar, where opening one could switch tabs instead.
  Future<void> pump(WidgetTester tester) async {
    final settings = AppSettings.sensibleDefaults().copyWith(
      pinepodsServer: 'https://pods.example.com',
      pinepodsApiKey: 'key',
      pinepodsUserId: 1,
      bottomBarHidden: const [],
    );
    final settingsBloc = _MockSettingsBloc();
    when(() => settingsBloc.currentSettings).thenReturn(settings);
    when(() => settingsBloc.settings).thenAnswer((_) => Stream.value(settings));

    final episodeBloc = _MockEpisodeBloc();
    when(() => episodeBloc.fetchDownloads).thenReturn((_) {});
    when(() => episodeBloc.downloads)
        .thenAnswer((_) => Stream.value(BlocPopulatedState<List<Episode>>(results: const [])));

    final repository = _MockRepository();
    when(repository.findDownloads).thenAnswer((_) async => []);
    when(repository.findPinepodsEpisodes).thenAnswer((_) async => []);
    when(repository.getPendingActions).thenAnswer((_) async => []);
    final podcastService = MockPodcastService();
    when(() => podcastService.repository).thenReturn(repository);
    final podcastBloc = _MockPodcastBloc();
    when(() => podcastBloc.podcastService).thenReturn(podcastService);

    pager = PagerBloc();
    addTearDown(pager.dispose);
    await tester.pumpWidget(MultiProvider(
      providers: [
        Provider<SettingsBloc>.value(value: settingsBloc),
        Provider<AudioBloc>.value(value: _MockAudioBloc()),
        Provider<EpisodeBloc>.value(value: episodeBloc),
        Provider<PodcastBloc>.value(value: podcastBloc),
        Provider<PagerBloc>.value(value: pager),
      ],
      child: const MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Scaffold(body: CustomScrollView(slivers: [PinepodsHome()])),
      ),
    ));
    await tester.pumpAndSettle();
  }

  /// The queue is decoded in an isolate, which only finishes in real time.
  Future<void> settle(WidgetTester tester) async {
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));
    while (find.byType(CircularProgressIndicator).evaluate().isNotEmpty) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 10)));
      await tester.pump();
    }
    await tester.pumpAndSettle();
  }

  for (final (tile, count, page) in [
    ('Saved', 'saved_count', PinepodsSaved),
    ('Downloaded', 'downloaded_count', PinepodsDownloads),
    ('Queue', 'queue_count', PinepodsQueue),
  ]) {
    testWidgets('$tile opens on top of Home and comes back to a fresh count', (tester) async {
      await http.runWithClient(() async {
        await pump(tester);
        expect(find.text('${counts[count]}'), findsOneWidget);

        await tester.tap(find.text(tile));
        await settle(tester);
        expect(find.byType(page), findsOneWidget);
        expect(pager.page.value, 0, reason: 'Home is still the open tab');

        counts[count] = 44;
        await tester.tap(find.byType(BackButton));
        await tester.pumpAndSettle();
        expect(find.byType(page), findsNothing);
        expect(find.text('44'), findsOneWidget);
      }, () => MockClient(server));
    });
  }
}
