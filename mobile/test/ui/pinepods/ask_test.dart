// Asking about transcripts: there while the server has a language model to answer with, and
// without a trace the rest of the time.

import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';
import 'package:pinepods_mobile/services/ask/recap_service.dart';
import 'package:pinepods_mobile/ui/pinepods/ask.dart';
import 'package:pinepods_mobile/ui/settings/recap_setting.dart';
import 'package:pinepods_mobile/ui/widgets/transcript_hit_card.dart';

final _ask = AskService.instance;

const _on = {'enabled': true, 'available': true, 'connected': true, 'ask_ready': true, 'ask_remote': false};

/// What servers say while there's nothing to answer with.
final _offStates = <String, (int, Object)>{
  'the AI switch is off': (200, {..._on, 'enabled': false, 'available': false, 'ask_ready': false}),
  'no AI container is set up': (200, {..._on, 'available': false, 'connected': false, 'ask_ready': false}),
  'the AI container is down': (200, {..._on, 'connected': false, 'ask_ready': false}),
  'only transcription is set up': (200, {..._on, 'transcription_ready': true, 'ask_ready': false}),
  'the server is older': (200, {'enabled': true, 'available': true, 'connected': true}),
  'the server has no AI at all': (404, {}),
};

const _episode = {
  'episode_id': 7,
  'podcast_id': 3,
  'title': 'Bread at home',
  'podcast': 'Kitchen Talk',
  'artwork': '',
  'audio_url': 'https://example.test/7.mp3',
  'published': '2026-10-02T08:00:00',
  'duration': 1800,
};

Map<String, Object?> _answered(String question, {List<Object> claims = const [], String? nothing}) => {
      'ask_id': 11,
      'thread_id': 5,
      'question': question,
      'status': 'done',
      'answer': {
        'claims': claims,
        'sources': claims.isEmpty
            ? []
            : [
                {'episode_id': 7, 'start': 83.0, 'text': 'I feed my sourdough starter twice a day.'},
              ],
        'episodes': claims.isEmpty ? [] : [_episode],
        'nothing': nothing,
        'searched': 4,
      },
    };

class _Server {
  int status = 200;
  Object aiStatus = _on;
  Object? thread;
  Object summary = {'status': 'none'};
  Object chapters = {'status': 'none'};
  Map<String, Object?> recapOffer = {'offer': true, 'mode': 'ask', 'days': 4};
  Map<String, Object?> recap = {'status': 'running', 'stage': 'reading'};
  Map<String, Object?> recapSettings = {'mode': 'ask', 'after_days': 3};
  Map<String, Object?> answer = _answered('');
  final seen = <http.Request>[];

  Iterable<http.Request> get asked => seen.where((r) => r.url.path.contains('/ask'));

  Future<http.Response> handle(http.Request r) async {
    seen.add(r);
    http.Response ok(Object? body) =>
        http.Response(jsonEncode(body), 200, headers: {'content-type': 'application/json; charset=utf-8'});
    final path = r.url.path;
    if (path.endsWith('/ai_status')) return http.Response(jsonEncode(aiStatus), status);
    if (path.endsWith('/ask') && r.method == 'POST') return ok({'ask_id': 11, 'thread_id': 5});
    if (path.endsWith('/ask/11')) return ok(answer);
    if (path.endsWith('/ask/threads')) return ok({'threads': [if (thread != null) thread]});
    if (path.endsWith('/ask/summary')) return ok(summary);
    if (path.endsWith('/ask/chapters')) return ok(chapters);
    if (path.endsWith('/ask/recap_offer')) return ok(recapOffer);
    if (path.endsWith('/ask/recap')) return ok(recap);
    if (path.endsWith('/ask/recap_settings')) {
      if (r.method == 'POST') recapSettings = {...recapSettings, ...jsonDecode(r.body) as Map<String, Object?>};
      return ok(recapSettings);
    }
    if (path.endsWith('/ask/catch_up')) {
      return ok({
        'episodes': [
          {'episode': _episode, 'summary': summary}
        ]
      });
    }
    return http.Response('{}', 404);
  }

  void switchOff() => aiStatus = _offStates['the AI switch is off']!.$2;
}

void main() {
  late _Server server;
  setUp(() {
    server = _Server();
    _ask.feature.value = const AskFeature();
    RecapService.instance.dismiss();
  });

  void testAsk(String name, Future<void> Function(WidgetTester tester) body) => testWidgets(
        name,
        (tester) => http.runWithClient(() async {
          await body(tester);
          // Ends the timers.
          await tester.pumpWidget(const SizedBox());
        }, () => MockClient(server.handle)),
      );

  Future<void> show(WidgetTester tester, Widget child) async {
    await _ask.signIn('https://pods.test', 'key');
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: child),
    ));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
  }

  final entries = SingleChildScrollView(
    child: Column(children: [
      const AskSearchEntry(query: 'bread'),
      EpisodeSummarySection(episodeId: 7, title: 'Bread at home', onPlayFrom: (_) {}),
      EpisodeChaptersSection(episodeId: 7, onPlayFrom: (_) {}, onMade: () {}),
      const PodcastAskActions(podcastId: 3, title: 'Kitchen Talk'),
      const AskRemoteNotice(),
      const RecapCard(),
      const RecapSetting(),
    ]),
  );

  for (final MapEntry(key: state, value: (status, body)) in _offStates.entries) {
    testAsk('nothing shows or runs while $state', (tester) async {
      server
        ..status = status
        ..aiStatus = body;
      await show(tester, entries);
      expect(_ask.feature.value.ready, isFalse);
      expect(find.byType(Text), findsNothing);
      expect(find.byType(Icon), findsNothing);
      expect(find.byType(OutlinedButton), findsNothing);
      expect(tester.getSize(find.byType(AskSearchEntry)).height, 0);
      expect(tester.getSize(find.byType(EpisodeSummarySection)).height, 0);
      expect(tester.getSize(find.byType(PodcastAskActions)).height, 0);
      await tester.pump(const Duration(minutes: 1));
      expect(server.asked, isEmpty);
    });
  }

  testAsk('nothing shows when signed out', (tester) async {
    await show(tester, entries);
    await _ask.signIn(null, null);
    await tester.pump();
    expect(find.byType(Text), findsNothing);
  });

  testAsk('the entries show once there is a language model', (tester) async {
    await show(tester, entries);
    for (final label in [
      'Ask your library',
      'Summarise',
      'Ask about this episode',
      'Catch me up',
      'Ask about this podcast'
    ]) {
      expect(find.text(label), findsOneWidget, reason: label);
    }
    expect(find.textContaining('external AI service'), findsNothing);

    server.aiStatus = {..._on, 'ask_remote': true};
    await _ask.refresh();
    await tester.pump();
    expect(find.textContaining('external AI service'), findsWidgets);

    server.switchOff();
    await _ask.refresh();
    await tester.pump();
    expect(find.byType(Text), findsNothing);
  });

  testAsk('the check of what is showing asks only while something is', (tester) async {
    await show(tester, const AskSearchEntry());
    server.switchOff();
    _ask.checkIfShowing();
    await tester.pump();
    await tester.pump();
    expect(find.byType(Text), findsNothing);
    final asked = server.seen.length;
    _ask.checkIfShowing();
    await tester.pump();
    expect(server.seen.length, asked);
  });

  testAsk('times play the copy a transcript was made from', (tester) async {
    expect(AskEpisode.fromJson({..._episode, 'downloaded': true}).toEpisode().downloaded, isTrue);
    expect(AskEpisode.fromJson(_episode).toEpisode().downloaded, isFalse);
  });

  testAsk('no answer from the server keeps what is known', (tester) async {
    await show(tester, entries);
    server.status = 500;
    await http.runWithClient(_ask.refresh, () => MockClient((_) async => throw http.ClientException('offline')));
    expect(_ask.feature.value.ready, isTrue);
  });

  testAsk('an episode without a transcript has no summary card', (tester) async {
    server.summary = {'status': 'no_transcript'};
    await show(tester, EpisodeSummarySection(episodeId: 7, title: 'x', onPlayFrom: (_) {}));
    expect(find.byType(Text), findsNothing);
  });

  testAsk('key points play from their time', (tester) async {
    server.summary = {
      'status': 'ready',
      'summary': 'How to bake bread.',
      'points': [
        {'text': 'Feed the starter', 'start': 83.0},
        {'text': 'No time known', 'start': null},
      ],
      'source': 'upload',
    };
    final played = <double>[];
    await show(tester, EpisodeSummarySection(episodeId: 7, title: 'x', onPlayFrom: played.add));
    expect(find.text('How to bake bread.'), findsOneWidget);
    expect(find.textContaining('Only you can see it'), findsOneWidget);
    expect(find.byType(MomentButton), findsOneWidget);
    await tester.tap(find.byType(MomentButton));
    expect(played, [83.0]);
  });

  testAsk('chapters are made on request, played from, and handed to the player once', (tester) async {
    final played = <double>[];
    var made = 0;
    await show(tester, EpisodeChaptersSection(episodeId: 7, onPlayFrom: played.add, onMade: () => made++));
    server.chapters = {'status': 'running', 'progress': 0.5, 'stage': 'reading'};
    await tester.tap(find.text('Make chapters'));
    await tester.pump();
    await tester.pump();
    expect(find.text('Make chapters'), findsNothing);
    expect(jsonDecode(server.asked.last.body), {'episode_id': 7, 'again': false});
    server.chapters = {
      'status': 'ready',
      'chapters': [
        {'startTime': 0, 'title': 'Hello'},
        {'startTime': 200, 'title': 'Bread'},
      ],
    };
    await tester.pump(const Duration(seconds: 2));
    await tester.pump();
    expect(made, 1);
    await tester.tap(find.byType(MomentButton).last);
    expect(played, [200.0]);
    await tester.tap(find.text('Make them again'));
    await tester.pump();
    expect(jsonDecode(server.asked.last.body), {'episode_id': 7, 'again': true});
  });

  testAsk('an episode with chapters of its own is offered none', (tester) async {
    server.chapters = {'status': 'none', 'has_own': true};
    await show(tester, EpisodeChaptersSection(episodeId: 7, onPlayFrom: (_) {}, onMade: () {}));
    expect(find.byType(Text), findsNothing);
  });

  Future<void> openPage(WidgetTester tester) async {
    await show(tester, Builder(builder: (c) => TextButton(onPressed: () => openAskPage(c), child: const Text('open'))));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
  }

  Future<void> ask(WidgetTester tester, String question) async {
    server.answer['question'] = question;
    await tester.enterText(find.byType(TextField), question);
    await tester.pump();
    await tester.tap(find.byTooltip('Ask'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
  }

  testAsk('a question is asked, answered and followed up', (tester) async {
    server.answer = _answered('', claims: [
      {
        'text': 'The host feeds <b>hers</b> twice a day.',
        'sources': [1, 9]
      },
    ]);
    await openPage(tester);
    await ask(tester, 'Who feeds a starter?');
    expect(find.byType(CircularProgressIndicator), findsWidgets);
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    // Plain text, and only sources that exist.
    expect(find.text('The host feeds <b>hers</b> twice a day.'), findsOneWidget);
    expect(find.text('01:23'), findsNWidgets(2));
    expect(find.text('Bread at home'), findsOneWidget);

    await ask(tester, 'And where?');
    final last = server.seen.lastWhere((r) => r.method == 'POST');
    expect(jsonDecode(last.body)['thread_id'], 5);
  });

  testAsk('what was said can be noted, and the podcast opened', (tester) async {
    server.answer = _answered('', claims: [
      {
        'text': 'The host does.',
        'sources': [1]
      },
    ]);
    await openPage(tester);
    await ask(tester, 'Who feeds a starter?');
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(find.widgetWithText(InkWell, 'Kitchen Talk'), findsWidgets);
    expect(find.byTooltip('Make clip'), findsNothing, reason: 'the server has not said it can');
    await tester.tap(find.byTooltip('Add note'));
    await tester.pumpAndSettle();
    expect(find.text('New highlight'), findsOneWidget);
    expect(find.widgetWithText(TextField, '1:23'), findsOneWidget);
    expect(find.widgetWithText(TextField, '1:28'), findsOneWidget);
  });

  test('a moment knows its end, and the note or clip already made of it', () {
    AskSource source(Object? start, [Object? end]) =>
        AskSource.fromJson({'episode_id': 7, 'start': start, 'end': end, 'text': 'Feed it twice a day.'});
    ListeningNote note({double? start, double? end, String text = '', String? title}) => ListeningNote(
        clientId: 'a', item: NoteItem.episode, episodeId: 7, start: start, end: end, text: text, title: title);
    expect(source(83.0, 95.5).stretch, (83.0, 95.5));
    expect(source(83.0).stretch, (83.0, 88.0), reason: 'older answers have no end');
    expect(source(null).stretch, isNull);

    final said = source(83.0, 95.0);
    expect(said.keptIn([note(start: 84, end: 90)], clip: false), isNotNull);
    expect(said.keptIn([note(start: 84, end: 90)], clip: true), isNull);
    expect(said.keptIn([note(start: 84, end: 90, title: '')], clip: true), isNotNull);
    expect(said.keptIn([note(start: 70, end: 83), note(start: 95, end: 99), note()], clip: false), isNull);
    expect(source(null).keptIn([note(text: '“Feed it twice a day.” Yes!')], clip: false), isNotNull);
  });

  testAsk('matches show while the answer is written, then a draft', (tester) async {
    final done = _answered('', claims: [
      {
        'text': 'The host does.',
        'sources': [1]
      },
    ]);
    final found = done['answer']! as Map<String, Object?>;
    server.answer = {
      ...done,
      'status': 'running',
      'stage': 'searching',
      'answer': null,
      'so_far': {...found, 'claims': []},
    };
    await openPage(tester);
    await ask(tester, 'Who feeds a starter?');
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(find.text('Searching transcripts'), findsOneWidget);
    expect(find.text('Matches so far'), findsOneWidget);
    expect(find.text('Bread at home'), findsOneWidget);
    expect(find.text('01:23'), findsOneWidget);

    server.answer = {...server.answer, 'stage': 'checking', 'so_far': found};
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(find.text('The host does.'), findsOneWidget);
    expect(find.text('Checking it against the transcripts'), findsOneWidget);
    expect(find.text('Matches so far'), findsNothing);

    server.answer = done;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.text('The host does.'), findsOneWidget);
    expect(find.text('Checking it against the transcripts'), findsNothing);
  });

  testAsk('nothing found is said plainly', (tester) async {
    server.answer = _answered('', nothing: 'no_answer');
    await openPage(tester);
    await ask(tester, 'Who went to Mars?');
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(find.text('Nothing found on that'), findsOneWidget);
    expect(find.textContaining('4 transcripts were searched'), findsOneWidget);
    expect(find.text('Where it was said'), findsNothing);
  });

  testAsk('earlier questions can be deleted', (tester) async {
    server.thread = {'thread_id': 5, 'question': 'Who feeds a starter?', 'questions': 2};
    await openPage(tester);
    expect(find.text('1 follow-up'), findsOneWidget);
    await tester.tap(find.byTooltip('Delete'));
    await tester.pumpAndSettle();
    expect(server.seen.where((r) => r.method == 'DELETE'), isEmpty);
    await tester.tap(find.widgetWithText(TextButton, 'Delete'));
    await tester.pump();
    expect(server.seen.singleWhere((r) => r.method == 'DELETE').url.path, endsWith('/ask/threads/5'));
    await tester.pumpAndSettle();
  });

  testAsk('switching AI off closes the open page', (tester) async {
    await openPage(tester);
    expect(find.byType(AskPage), findsOneWidget);
    server.switchOff();
    await tester.pump(const Duration(seconds: 16));
    await tester.pumpAndSettle();
    expect(find.byType(AskPage), findsNothing);
    expect(find.text('open'), findsOneWidget);
  });

  testAsk('a refusal from the server closes the page too', (tester) async {
    await openPage(tester);
    // Off since the last check.
    await http.runWithClient(() async {
      await tester.enterText(find.byType(TextField), 'Anything?');
      await tester.pump();
      await tester.tap(find.byTooltip('Ask'));
    }, () => MockClient(server.handle));
    server.switchOff();
    await expectLater(
      http.runWithClient(() => _ask.ask('x'), () => MockClient((_) async => http.Response('{}', 503))),
      throwsA(isA<AskException>().having((e) => e.gone, 'gone', isTrue)),
    );
    await tester.pumpAndSettle();
    expect(find.byType(AskPage), findsNothing);
    expect(find.byType(SnackBar), findsNothing);
  });

  testAsk('opened while the feature is off, the page is not there', (tester) async {
    server.switchOff();
    await openPage(tester);
    expect(find.byType(AskPage), findsNothing);
  });

  testAsk('catching up offers what has no summary yet', (tester) async {
    await show(tester, const PodcastAskActions(podcastId: 3, title: 'Kitchen Talk'));
    await tester.tap(find.text('Catch me up'));
    await tester.pumpAndSettle();
    expect(find.text('Bread at home'), findsOneWidget);
    server.summary = {'status': 'ready', 'summary': 'How to bake bread.', 'points': []};
    await tester.tap(find.text('Summarise 1 episode'));
    await tester.pumpAndSettle();
    expect(find.text('How to bake bread.'), findsOneWidget);
    expect(find.text('Summarise 1 episode'), findsNothing);
  });

  Iterable<http.Request> madeRecaps() => server.seen.where((r) => r.url.path.endsWith('/ask/recap'));
  const recapDone = {
    'status': 'ready',
    'earlier': 'It was about bread.',
    'recent': 'They compared ovens.',
    'moments': [
      {'text': 'Rye takes longer', 'start': 700.0}
    ],
  };

  testAsk('a recap is made only when asked for', (tester) async {
    server.aiStatus = {..._on, 'ask_remote': true};
    await show(tester, const RecapCard());
    expect(find.byType(Text), findsNothing);

    await RecapService.instance.resumed(7, 754.6);
    await tester.pump();
    expect(server.seen.last.url.query, 'episode_id=7&position=754');
    expect(find.textContaining('4 days ago'), findsOneWidget);
    expect(find.textContaining('external AI service'), findsOneWidget);
    expect(madeRecaps(), isEmpty);

    await tester.tap(find.text('Recap'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.text('Reading what was said'), findsOneWidget);
    server.recap = recapDone;
    await tester.pump(RecapService.pollEvery);
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.textContaining('They compared ovens.'), findsOneWidget);
    expect(find.text('Rye takes longer'), findsOneWidget);
    expect(find.textContaining('12:34'), findsNWidgets(2));

    await tester.tap(find.text("Don't offer recaps"));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.textContaining('They compared ovens.'), findsNothing);
    expect(server.recapSettings['mode'], 'off');
  });

  testAsk('a recap can come by itself, and stays away once dismissed', (tester) async {
    server.recapOffer = {'offer': true, 'mode': 'auto', 'days': 1};
    await show(tester, const RecapCard());
    await RecapService.instance.resumed(7, 754);
    await tester.pump();
    expect(find.text('Reading what was said'), findsOneWidget);
    await tester.tap(find.byTooltip('Dismiss'));
    server.recap = recapDone;
    final before = server.seen.length;
    await tester.pump(RecapService.pollEvery * 2);
    expect(find.byType(Text), findsNothing);
    expect(server.seen, hasLength(before), reason: 'nobody is waiting for it');
  });

  testAsk('no recap is offered when the server says so', (tester) async {
    server.recapOffer = {'offer': false, 'mode': 'ask', 'days': 0};
    await show(tester, const RecapCard());
    await RecapService.instance.resumed(7, 754);
    await tester.pump();
    expect(find.byType(Text), findsNothing);
  });

  testAsk('when recaps are offered can be chosen', (tester) async {
    server.aiStatus = {..._on, 'ask_remote': true};
    await show(tester, const SingleChildScrollView(child: RecapSetting()));
    await tester.pump();
    expect(find.textContaining('external AI service'), findsOneWidget);
    await tester.tap(find.text('3 days'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('1 week').last);
    await tester.pumpAndSettle();
    expect(server.recapSettings, {'mode': 'ask', 'after_days': 7});
    await tester.tap(find.text('Ask me'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Off').last);
    await tester.pumpAndSettle();
    expect(server.recapSettings['mode'], 'off');
    expect(find.text('Offer a recap after'), findsNothing);
  });
}
