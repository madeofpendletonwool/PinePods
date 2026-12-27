import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/entities/auto_queue_filter.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/widgets/auto_queue_filter_sheet.dart';

void main() {
  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) =>
      PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key-1');

  test('reads the filter, and nothing from a server without it', () async {
    Future<AutoQueueFilter?> read(String body, [int status = 200]) =>
        serviceWith((_) async => http.Response(body, status)).getAutoQueueFilter(12, 3);
    final filter = await read(
        '{"auto_queue": true, "priority": 0, "filter": {"skip_phrases": ["best of"], "min_minutes": 5, "max_minutes": null}}');
    expect(filter!.toJson(), {'skip_phrases': ['best of'], 'min_minutes': 5, 'max_minutes': null});
    expect(filter.isEmpty, isFalse);
    expect((await read('{"filter": {"skip_phrases": []}}'))!.isEmpty, isTrue);
    expect(await read('{"auto_queue": true, "priority": 0}'), isNull);
    expect(await read('nope', 500), isNull);
  });

  test('saves the filter and returns what the server kept', () async {
    late http.Request sent;
    final service = serviceWith((request) async {
      sent = request;
      return http.Response('{"skip_phrases": ["rerun"], "min_minutes": null, "max_minutes": 90}', 200);
    });
    final stored = await service.setAutoQueueFilter(
        12, 3, const AutoQueueFilter(skipPhrases: ['rerun', 'RERUN'], maxMinutes: 90));
    expect(sent.url.path, '/api/data/set_auto_queue_filter');
    expect(jsonDecode(sent.body), {
      'podcast_id': 12,
      'user_id': 3,
      'skip_phrases': ['rerun', 'RERUN'],
      'min_minutes': null,
      'max_minutes': 90,
    });
    expect(stored.skipPhrases, ['rerun']);
    await expectLater(serviceWith((_) async => http.Response('{}', 400)).setAutoQueueFilter(12, 3, stored), throwsException);
  });

  testWidgets('the sheet sends one phrase per line and stays open on an error', (tester) async {
    AutoQueueFilter? sent, result;
    var fail = true;
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async => result = await showAutoQueueFilterSheet(
              context,
              const AutoQueueFilter(skipPhrases: ['best of'], minMinutes: 5),
              (filter) async {
                sent = filter;
                if (fail) throw Exception('nope');
                return filter;
              },
            ),
            child: const Text('open'),
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    expect(find.text('best of'), findsOneWidget);

    await tester.enterText(find.byType(TextField).first, ' best of \n\nrediffusion');
    await tester.enterText(find.byType(TextField).last, '60');
    await tester.tap(find.byType(FilledButton));
    await tester.pumpAndSettle();
    expect(find.textContaining('nope'), findsOneWidget);
    expect(result, isNull);

    fail = false;
    await tester.tap(find.byType(FilledButton));
    await tester.pumpAndSettle();
    expect(find.byType(TextField), findsNothing);
    expect(sent!.toJson(), {'skip_phrases': ['best of', 'rediffusion'], 'min_minutes': 5, 'max_minutes': 60});
    expect(result, same(sent));
  });
}
