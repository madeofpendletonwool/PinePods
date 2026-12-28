// Related moments and similar episodes: shown when the server finds some, and without a trace otherwise.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/related.dart';

const _episode = {'episode_id': 7, 'podcast_id': 3, 'title': 'Taking a break', 'podcast': 'Work Talk'};

void main() {
  final seen = <Uri>[];

  PinepodsService server(Object body, [int status = 200]) => PinepodsService(
        client: MockClient((r) async {
          seen.add(r.url);
          return http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json; charset=utf-8'});
        }),
      )..setCredentials('https://pods.example.com', 'key-1');

  Future<void> show(WidgetTester tester, Widget child) async {
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: SingleChildScrollView(child: child)),
    ));
    await tester.pumpAndSettle();
  }

  setUp(seen.clear);

  testWidgets('moments related to a search can be played', (tester) async {
    final service = server({
      'moments': [
        {'episode': _episode, 'source': 'generated', 'start': 754.0, 'text': 'I just couldn’t get up anymore'},
        {'episode': _episode, 'source': 'feed', 'start': null, 'text': 'no times here'},
      ],
    });
    final played = <(int, double)>[];
    Widget section(String query) => RelatedMomentsSection(
        service: service, query: query, onPlayFrom: (episode, seconds) => played.add((episode.id, seconds)));
    await show(tester, section('burning out'));
    expect(seen.single.path, '/api/data/transcripts/related');
    expect(seen.single.queryParameters, {'q': 'burning out'});
    expect(find.text('Related moments'), findsOneWidget);
    expect(find.text('I just couldn’t get up anymore'), findsOneWidget);
    await tester.tap(find.text('12:34'));
    expect(played, [(7, 754.0)]);

    await show(tester, section('something else'));
    expect(seen.last.queryParameters['q'], 'something else');
  });

  testWidgets('an episode shows others about the same', (tester) async {
    await show(tester, SimilarEpisodesSection(service: server({'episodes': [_episode]}), episodeId: 5));
    expect(seen.single.toString(), 'https://pods.example.com/api/data/transcripts/similar_episodes?episode_id=5');
    expect(find.text('More like this'), findsOneWidget);
    expect(find.text('Taking a break'), findsOneWidget);
  });

  testWidgets('nothing shows without an index, or on an older server', (tester) async {
    for (final service in [server({'episodes': <Object>[], 'moments': <Object>[]}), server({'detail': 'Not Found'}, 404)]) {
      await show(
          tester,
          Column(children: [
            SimilarEpisodesSection(key: UniqueKey(), service: service, episodeId: 5),
            RelatedMomentsSection(key: UniqueKey(), service: service, query: 'burning out', onPlayFrom: (_, _) {}),
          ]));
      expect(find.byType(Text), findsNothing);
    }
  });
}
