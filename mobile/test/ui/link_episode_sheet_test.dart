import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/link_episode_sheet.dart';

void main() {
  final requests = <http.Request>[];

  Future<void> show(WidgetTester tester, Map<String, (int, Object)> routes) async {
    requests.clear();
    final service = PinepodsService(client: MockClient((request) async {
      requests.add(request);
      final (status, body) = routes[request.url.pathSegments.last] ?? (404, const {});
      return http.Response(jsonEncode(body), status, headers: {'content-type': 'application/json; charset=utf-8'});
    }))
      ..setCredentials('https://pods.example.com', 'key');
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: LinkEpisodeSheet(service: service, userId: 42)),
    ));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField), ' https://show.example/one ');
    await tester.tap(find.text('Find'));
    await tester.pumpAndSettle();
  }

  Map<String, Object?> found(String title, {String? feed}) => {
        'title': title,
        'audio_url': 'https://cdn.example/$title.mp3',
        'podcast_title': 'The Show',
        'duration': 1500,
        'feed_url': feed,
      };

  testWidgets('an episode without a feed is kept, then saved', (tester) async {
    await show(tester, {
      'find_linked_episode': (200, {'kind': 'episode', 'problem': null, 'episodes': [found('One')]}),
      'add_single_episode': (200, {'episode_id': 7, 'podcast_id': 3}),
      'save_episode': (200, {'detail': 'ok'}),
    });
    expect(jsonDecode(requests.first.body), {'user_id': 42, 'url': 'https://show.example/one'});
    expect(find.text('One'), findsOneWidget);
    expect(find.textContaining('Single episodes'), findsOneWidget);
    expect(requests.map((r) => r.url.pathSegments.last), ['find_linked_episode', 'contains'],
        reason: 'nothing is added before it is confirmed');

    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(requests.map((r) => r.url.pathSegments.last), ['find_linked_episode', 'contains', 'add_single_episode', 'save_episode']);
    expect(find.text('Saved'), findsOneWidget);
  });

  testWidgets('a podcast offers its episodes, resolved through its feed', (tester) async {
    await show(tester, {
      'find_linked_episode': (200, {
        'kind': 'podcast',
        'problem': null,
        'episodes': [found('One', feed: 'https://f.example/rss'), found('Two', feed: 'https://f.example/rss')],
      }),
      'resolve_feed_episode': (200, {'episode_id': 7, 'podcast_id': 3, 'subscribed': false}),
      'queue_pod': (200, {'data': 'ok'}),
    });
    await tester.tap(find.text('Two'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Queue'));
    await tester.pumpAndSettle();
    expect(requests.map((r) => r.url.pathSegments.last), ['find_linked_episode', 'contains', 'resolve_feed_episode', 'queue_pod']);
    expect(jsonDecode(requests[2].body)['episode_title'], 'Two');
    expect(find.text('Added to the queue'), findsOneWidget);
  });

  testWidgets('an episode goes to the inbox when the server can do that', (tester) async {
    final kept = {
      'find_linked_episode': (200, {'kind': 'episode', 'problem': null, 'episodes': [found('One')]}),
      'add_single_episode': (200, {'episode_id': 7, 'podcast_id': 3}),
    };
    await show(tester, {
      ...kept,
      'contains': (200, {'episodes': []}),
      'add': (200, {'changed': 1}),
    });
    await tester.tap(find.text('Inbox'));
    await tester.pumpAndSettle();
    expect(jsonDecode(requests.firstWhere((r) => r.url.path.endsWith('/inbox/add')).body), {
      'episodes': [
        {'episode_id': 7, 'is_youtube': false},
      ],
    });
    expect(find.text('Added to the inbox'), findsOneWidget);

    await tester.pumpWidget(const SizedBox());
    await show(tester, kept);
    expect(find.text('Inbox'), findsNothing);
    expect(find.text('Save'), findsOneWidget);
  });

  testWidgets('says plainly when there is nothing, or the server is too old', (tester) async {
    await show(tester, {
      'find_linked_episode': (200, {'kind': 'nothing', 'problem': null, 'episodes': []}),
    });
    expect(find.text('No episode found at that link'), findsOneWidget);
    expect(find.text('Search instead'), findsOneWidget);

    await show(tester, {});
    expect(find.text('This needs a newer PinePods server.'), findsOneWidget);
  });
}
