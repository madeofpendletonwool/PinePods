// The transcript part of the episode page on servers with and without AI.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_ai_section.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';

import '../../support/factories.dart';

void main() {
  Future<List<http.Request>> show(WidgetTester tester, Map<String, dynamic> transcripts,
      {bool isYoutube = false, bool ai = false, List<Map<String, dynamic>> segments = const []}) async {
    final sent = <http.Request>[];
    final service = PinepodsService(client: MockClient((request) async {
      sent.add(request);
      final body = switch (request.url.path.split('/').last) {
        'episode_transcript' => transcripts,
        'ai_status' when ai => {
            'available': true,
            'transcription_ready': true,
            'ad_removal_ready': true,
            'downloads_enabled': true,
          },
        'episode_skip_segments' => {'segments': segments, 'ad_audio': null, 'is_youtube': isYoutube},
        _ => const {},
      };
      return http.Response(jsonEncode(body), 200);
    }))
      ..setCredentials('https://pods.example.com', 'key-1');
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: SingleChildScrollView(
          child: EpisodeAiSection(
            episode: buildPinepodsEpisode(isYoutube: isYoutube),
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

  const ads = [
    {'segment_id': 1, 'kind': 'ad', 'start_time': 5.0, 'end_time': 9.0, 'source': 'auto-ad', 'status': 'active'},
    {'segment_id': 2, 'kind': 'ad', 'start_time': 60.0, 'end_time': 75.0, 'source': 'sponsorblock', 'status': 'active'},
  ];

  testWidgets("a video lists AI's ads to review next to SponsorBlock's", (tester) async {
    final sent = await show(tester, {'transcript': null, 'uploaded': null, 'is_youtube': true},
        isYoutube: true, ai: true, segments: ads);
    expect(find.text('SponsorBlock'), findsOneWidget);
    expect(find.byIcon(PhosphorIconsRegular.x), findsOneWidget);
    expect(find.text('Upload transcript'), findsNothing);

    // Every copy of a video is the same, so nothing is asked about downloading it.
    await tester.tap(find.byIcon(PhosphorIconsRegular.prohibit));
    await tester.pumpAndSettle();
    final detect = sent.firstWhere((r) => r.url.path.endsWith('/detect_ads'));
    expect(jsonDecode(detect.body), containsPair('is_youtube', true));
  });

  testWidgets('a server that only does episodes shows nothing for a video', (tester) async {
    await show(tester, {'transcript': null, 'uploaded': null}, isYoutube: true, ai: true, segments: ads);
    expect(find.byType(OutlinedButton), findsNothing);
  });
}
