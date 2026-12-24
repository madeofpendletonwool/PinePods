// The transcript part of the episode page on servers with and without AI.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_ai_section.dart';

import '../../support/factories.dart';

void main() {
  Future<List<http.Request>> show(WidgetTester tester, Map<String, dynamic> transcripts) async {
    final sent = <http.Request>[];
    final service = PinepodsService(client: MockClient((request) async {
      sent.add(request);
      final body = request.url.path.endsWith('/episode_transcript') ? transcripts : const {};
      return http.Response(jsonEncode(body), 200);
    }))
      ..setCredentials('https://pods.example.com', 'key-1');
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: SingleChildScrollView(
          child: EpisodeAiSection(
            episode: buildPinepodsEpisode(),
            userId: 3,
            pinepodsService: service,
            onSeek: (_) async {},
            onSegmentsChanged: () async {},
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
    return sent;
  }

  testWidgets('without AI a transcript can still be uploaded', (tester) async {
    await show(tester, {'transcript': null, 'uploaded': null});
    expect(find.text('Upload transcript'), findsOneWidget);
    expect(find.text('Transcribe'), findsNothing);
    expect(find.text('Remove upload'), findsNothing);
  });

  testWidgets('older servers show nothing', (tester) async {
    await show(tester, {'transcript': null});
    expect(find.text('Upload transcript'), findsNothing);
  });

  testWidgets('a plain upload is shown as text and can be removed', (tester) async {
    final sent = await show(tester, {
      'transcript': null,
      'uploaded': {'source': 'upload', 'status': 'complete', 'full_text': 'Ann: <b>hi</b>\nBob: hello', 'segments': null},
    });
    expect(find.text('Replace upload'), findsOneWidget);
    await tester.tap(find.byType(ExpansionTile));
    await tester.pumpAndSettle();
    expect(find.text('Ann: <b>hi</b>'), findsOneWidget);
    expect(find.text('Bob: hello'), findsOneWidget);

    await tester.tap(find.text('Remove upload'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Remove upload'));
    await tester.pumpAndSettle();
    expect(sent.last.method, 'DELETE');
    expect(find.text('Upload transcript'), findsOneWidget);
    expect(find.text('Bob: hello'), findsNothing);
  });
}
