import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_priority_picker.dart';

void main() {
  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) =>
      PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key-1');

  test('reads the priority, and nothing from a server without it', () async {
    Future<int?> read(String body, [int status = 200]) =>
        serviceWith((_) async => http.Response(body, status)).getPodcastPriority(12, 3);
    expect(await read('{"auto_queue": true, "priority": -1}'), -1);
    expect(await read('{"auto_queue": true}'), isNull);
    expect(await read('nope', 500), isNull);
  });

  test('saves the priority', () async {
    late http.Request sent;
    final service = serviceWith((request) async {
      sent = request;
      return http.Response('{"detail": "ok"}', 200);
    });
    expect(await service.setPodcastPriority(12, 3, 2), isTrue);
    expect(sent.url.path, '/api/data/set_podcast_priority');
    expect(jsonDecode(sent.body), {'podcast_id': 12, 'user_id': 3, 'priority': 2});
    expect(await serviceWith((_) async => http.Response('', 404)).setPodcastPriority(12, 3, 2), isFalse);
  });

  test('a playlist only sends its podcast order when it has one', () {
    Map<String, dynamic> body(String? order) => CreatePlaylistRequest(
          userId: 3,
          name: 'Turns',
          includeUnplayed: true,
          includePartiallyPlayed: true,
          includePlayed: false,
          sortOrder: 'date_asc',
          groupByPodcast: false,
          iconName: 'ph-playlist',
          podcastOrder: order,
        ).toJson();
    expect(body('alternate')['podcast_order'], 'alternate');
    expect(body(null).containsKey('podcast_order'), isFalse);
    expect(PlaylistData.fromJson({'playlist_id': 1, 'podcast_order': null}).supportsPodcastOrder, isTrue);
    expect(PlaylistData.fromJson({'playlist_id': 1}).supportsPodcastOrder, isFalse);
  });

  testWidgets('the picker returns the chosen priority', (tester) async {
    int? chosen;
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Builder(
        builder: (context) => TextButton(
          onPressed: () async => chosen = await showPodcastPriorityPicker(context, 0),
          child: const Text('open'),
        ),
      ),
    ));
    await tester.pumpAndSettle();
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    expect(find.text('Normal'), findsOneWidget);
    await tester.tap(find.text('Highest'));
    await tester.pumpAndSettle();
    expect(chosen, 2);
  });
}
