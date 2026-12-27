// Request/response contract for hiding episodes, the feed switch and completing a podcast.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

void main() {
  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) =>
      PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key');

  test('hiding and unhiding send the episodes', () async {
    final calls = <(String, Object?)>[];
    final service = serviceWith((req) async {
      calls.add((req.url.path, jsonDecode(req.body)));
      return http.Response('{"changed": 2}', 200);
    });

    expect(await service.setEpisodesHidden([(5, false), (6, true)], true), 2);
    await service.setEpisodesHidden([(5, false)], false);

    expect(calls[0].$1, '/api/data/episodes/hide');
    expect(calls[0].$2, {
      'episodes': [
        {'episode_id': 5, 'is_youtube': false},
        {'episode_id': 6, 'is_youtube': true},
      ],
    });
    expect(calls[1].$1, '/api/data/episodes/unhide');
  });

  test('completing before a date sends the day, not a time', () async {
    late Map<String, dynamic> body;
    final service = serviceWith((req) async {
      expect(req.url.path, '/api/data/podcast/9/complete');
      body = jsonDecode(req.body) as Map<String, dynamic>;
      return http.Response('{"changed": 412}', 200);
    });

    expect(await service.completePodcast(9, before: DateTime(2024, 3, 7, 23, 30), preview: true),
        (episodes: 412, downloadsDeleted: 0));
    expect(body, {'before': '2024-03-07', 'preview': true});
    await service.completePodcast(9);
    expect(body, {'before': null, 'preview': false});
  });

  test('a preview says how many downloads go with it', () async {
    final service = serviceWith((_) async => http.Response('{"changed": 412, "downloads_deleted": 3}', 200));
    expect(await service.completePodcast(9, preview: true), (episodes: 412, downloadsDeleted: 3));
  });

  test('a server without the endpoints is told apart from a missing podcast', () async {
    final old = serviceWith((_) async => http.Response('', 404));
    await expectLater(old.setEpisodesHidden([(1, false)], true), throwsA(isA<ServerTooOldException>()));
    await expectLater(old.getPodcastFeedEnabled(1), throwsA(isA<ServerTooOldException>()));
    await expectLater(old.completePodcast(1), throwsA(isA<ServerTooOldException>()));

    final gone = serviceWith((_) async => http.Response('{"detail": "Podcast not found"}', 404));
    await expectLater(gone.getPodcastFeedEnabled(1),
        throwsA(predicate((e) => e is! ServerTooOldException && '$e'.contains('Podcast not found'))));
  });

  test('the hidden list keeps only flagged episodes, as older servers send them all', () async {
    String? filter;
    final service = serviceWith((req) async {
      filter = req.url.queryParameters['filter'];
      return http.Response(
          jsonEncode({
            'episodes': [
              {'Episodeid': 1, 'Episodetitle': 'Kept'},
              {'Episodeid': 2, 'Episodetitle': 'Hidden', 'hidden': true},
            ],
          }),
          200);
    });

    final hidden = await service.getPodcastEpisodes(7, 9, hidden: true);
    expect(filter, 'hidden');
    expect(hidden.map((e) => e.episodeId), [2]);
    expect(hidden.single.hidden, isTrue);

    final shown = await service.getPodcastEpisodes(7, 9);
    expect(filter, isNull);
    expect(shown, hasLength(2));
  });
}
