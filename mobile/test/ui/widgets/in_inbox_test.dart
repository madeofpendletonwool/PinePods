// Putting episodes in the inbox by hand and taking them out.
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/in_inbox.dart';

void main() {
  final requests = <http.Request>[];

  PinepodsService service(Map<String, (int, Object)> routes) {
    requests.clear();
    return PinepodsService(client: MockClient((request) async {
      requests.add(request);
      final (status, body) = routes[request.url.path.split('/api/data/').last] ?? (404, '');
      return http.Response(body is String ? body : jsonEncode(body), status);
    }))
      ..setCredentials('https://pods.example.com', 'key');
  }

  List<Map<String, Object>> refs(List<(int, bool)> episodes) =>
      [for (final (id, video) in episodes) {'episode_id': id, 'is_youtube': video}];

  Future<void> show(WidgetTester tester, PinepodsService service, List<(int, bool)> episodes) async {
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: InInboxBuilder(
          episodes: episodes,
          service: service,
          builder: (context, inInbox) => TextButton(
            onPressed: () => changeInbox(service, ScaffoldMessenger.of(context), episodes, !inInbox),
            child: Text(inInbox ? 'take out' : 'add'),
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('an episode that is not there can be added', (tester) async {
    await show(
        tester,
        service({
          'inbox/contains': (200, {'episodes': []}),
          'inbox/add': (200, {'changed': 1}),
        }),
        [(5, false)]);
    var changes = 0;
    void count() => changes++;
    InboxChanges.instance.addListener(count);
    addTearDown(() => InboxChanges.instance.removeListener(count));

    await tester.tap(find.text('add'));
    await tester.pump();
    final add = requests.singleWhere((r) => r.url.path.endsWith('/inbox/add'));
    expect(jsonDecode(add.body), {'episodes': refs([(5, false)])});
    expect(find.text('Added to the inbox'), findsOneWidget);
    expect(find.text('Undo'), findsNothing);
    expect(changes, 1);
  });

  testWidgets('taking out offers to undo it', (tester) async {
    await show(
        tester,
        service({
          'inbox/contains': (200, {'episodes': refs([(5, true)])}),
          'inbox/dismiss': (200, {'changed': 1}),
          'inbox/restore': (200, {'changed': 1}),
        }),
        [(5, true)]);
    await tester.tap(find.text('take out'));
    await tester.pumpAndSettle();
    expect(find.text('Removed from the inbox'), findsOneWidget);
    await tester.tap(find.text('Undo'));
    await tester.pump();
    final restore = requests.singleWhere((r) => r.url.path.endsWith('/inbox/restore'));
    expect(jsonDecode(restore.body), {'episodes': refs([(5, true)])});
  });

  testWidgets('a selection is taken out only when all of it is there', (tester) async {
    final some = service({'inbox/contains': (200, {'episodes': refs([(1, false)])})});
    await show(tester, some, [(1, false), (2, false)]);
    expect(find.text('add'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    // A video with the same id is another item.
    await show(tester, some, [(1, true)]);
    expect(find.text('add'), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
    await show(tester, some, [(1, false)]);
    expect(find.text('take out'), findsOneWidget);
  });

  testWidgets('nothing is offered with an older server or without an answer', (tester) async {
    await show(tester, service(const {}), [(5, false)]);
    expect(find.byType(TextButton), findsNothing);
    await tester.pumpWidget(const SizedBox());
    await show(tester, service({'inbox/contains': (500, {'detail': 'broken'})}), [(5, false)]);
    expect(find.byType(TextButton), findsNothing);
  });

  testWidgets('a refusal is shown', (tester) async {
    await show(
        tester,
        service({
          'inbox/contains': (200, {'episodes': []}),
          'inbox/add': (404, {'detail': 'Episode not found'}),
        }),
        [(5, false)]);
    await tester.tap(find.text('add'));
    await tester.pump();
    expect(find.textContaining('Episode not found'), findsOneWidget);
  });
}
