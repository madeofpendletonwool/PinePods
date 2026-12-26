import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/hidden_episodes.dart';

PinepodsEpisode _episode(int id, {bool hidden = false, bool isYoutube = false}) => PinepodsEpisode.fromJson(
    {'episodeid': id, 'episodetitle': 'Episode $id', 'hidden': hidden, 'is_youtube': isYoutube});

class _List extends StatefulWidget {
  const _List();
  @override
  State<_List> createState() => _ListState();
}

class _ListState extends State<_List> with HidesEpisodes {
  final episodes = [_episode(901), _episode(902)];
  int reloads = 0;

  @override
  void onHiddenChanged(HiddenChange change) => setState(() {
        if (change.hidden) {
          episodes.removeWhere(change.covers);
        } else {
          reloads++;
        }
      });

  @override
  Widget build(BuildContext context) =>
      Text('${episodes.map((e) => e.episodeId).join(',')} reloads $reloads', textDirection: TextDirection.ltr);
}

void main() {
  testWidgets('a list drops hidden episodes and reloads when they come back', (tester) async {
    await tester.pumpWidget(const _List());
    // A video with the same id is a different item.
    HiddenEpisodes.instance.apply([(901, true)], true);
    await tester.idle();
    await tester.pump();
    expect(find.text('901,902 reloads 0'), findsOneWidget);

    HiddenEpisodes.instance.apply([(901, false)], true);
    await tester.idle();
    await tester.pump();
    expect(find.text('902 reloads 0'), findsOneWidget);
    expect(HiddenEpisodes.instance.isHidden(_episode(901)), isTrue);

    HiddenEpisodes.instance.apply([(901, false)], false);
    await tester.idle();
    await tester.pump();
    expect(find.text('902 reloads 1'), findsOneWidget);
    expect(HiddenEpisodes.instance.isHidden(_episode(901, hidden: true)), isFalse);
  });

  Future<void> openSheet(WidgetTester tester, Future<http.Response> Function(http.Request) handler,
      {bool beforeDate = false}) async {
    final service = PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key');
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: CompleteEpisodesSheet(service: service, podcastId: 9, beforeDate: beforeDate)),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('completing shows the count first and only then changes anything', (tester) async {
    final bodies = <Map<String, dynamic>>[];
    await openSheet(tester, (req) async {
      final body = jsonDecode(req.body) as Map<String, dynamic>;
      bodies.add(body);
      return http.Response('{"changed": ${body['before'] == null ? 412 : 380}}', 200);
    });
    expect(find.textContaining('412 episodes'), findsOneWidget);

    await tester.tap(find.text('Published before'));
    await tester.pumpAndSettle();
    expect(find.textContaining('380 episodes'), findsOneWidget);
    expect(bodies.every((b) => b['preview'] == true), isTrue);

    await tester.tap(find.text('Mark as completed'));
    await tester.pump();
    final done = bodies.where((b) => b['preview'] == false).single;
    expect(done['before'], matches(r'^\d{4}-\d{2}-\d{2}$'));
  });

  testWidgets('completing says how many downloads go with it, if any', (tester) async {
    await openSheet(tester, (req) async {
      final all = (jsonDecode(req.body) as Map<String, dynamic>)['before'] == null;
      return http.Response('{"changed": 412, "downloads_deleted": ${all ? 3 : 0}}', 200);
    });
    expect(find.textContaining('3 server downloads will be deleted'), findsOneWidget);

    await tester.tap(find.text('Published before'));
    await tester.pumpAndSettle();
    expect(find.textContaining('412 episodes'), findsOneWidget);
    expect(find.textContaining('server download'), findsNothing);
  });

  testWidgets('an older server says it needs an update', (tester) async {
    await openSheet(tester, (_) async => http.Response('', 404));
    expect(find.textContaining('needs an update'), findsOneWidget);
    expect(tester.widget<FilledButton>(find.byType(FilledButton)).onPressed, isNull);
  });
}
