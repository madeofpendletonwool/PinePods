// Keep-latest downloads (#655) and defaults for new podcasts (#592): what the app asks the server,
// and how it copes with servers that don't have them.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/settings/new_podcast_settings.dart';

void main() {
  final sent = <http.Request>[];
  setUp(sent.clear);

  MockClient answering(Map<String, Object> routes) => MockClient((request) async {
        sent.add(request);
        final body = routes[request.url.path.replaceFirst('/api/data/', '')];
        return http.Response(jsonEncode(body ?? {}), body == null ? 404 : 200);
      });
  PinepodsService service(http.Client client) =>
      PinepodsService(client: client)..setCredentials('https://pods.example.com', 'key-1');

  test('reads a podcast\'s number, and null from a server without the setting', () async {
    final answers = answering({
      'get_keep_latest_downloads': {'count': 4, 'customized': true}
    });
    await http.runWithClient(() async {
      expect(await service(answers).getKeepLatestDownloads(3, podcastId: 8), (count: 4, customized: true));
    }, () => answers);
    expect(jsonDecode(sent.single.body), {'user_id': 3, 'podcast_id': 8});

    final old = answering({});
    await http.runWithClient(() async {
      expect(await service(old).getKeepLatestDownloads(3), isNull);
    }, () => old);
  });

  test('going back to the default sends null', () async {
    final answers = answering({'podcast/set_keep_latest_downloads': {}});
    await http.runWithClient(() async {
      expect(await service(answers).setPodcastKeepLatestDownloads(3, 8, null), isTrue);
    }, () => answers);
    expect(jsonDecode(sent.single.body), {'user_id': 3, 'podcast_id': 8, 'count': null});
  });

  Future<void> open(WidgetTester tester, http.Client client) async {
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: NewPodcastSettingsPage(service: service(client), userId: 3),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('existing podcasts change only after confirming Apply to all', (tester) async {
    await open(
        tester,
        answering({
          'new_podcast_defaults/3': {'auto_download': false},
          'new_podcast_defaults': {'auto_download': true},
          'apply_option_to_podcasts': {'updated': 2},
        }));
    await tester.tap(find.byType(Switch).first);
    await tester.pumpAndSettle();
    expect(jsonDecode(sent.last.body), {'user_id': 3, 'option': 'auto_download', 'enabled': true});
    expect(tester.widget<Switch>(find.byType(Switch).first).value, isTrue);

    await tester.tap(find.text('Apply to all').first);
    await tester.pumpAndSettle();
    expect(sent.where((r) => r.url.path.endsWith('apply_option_to_podcasts')), isEmpty);
    await tester.tap(find.descendant(of: find.byType(AlertDialog), matching: find.text('Apply to all')));
    await tester.pumpAndSettle();
    expect(jsonDecode(sent.last.body), {'user_id': 3, 'option': 'auto_download', 'enabled': true});
    expect(sent.last.url.path, '/api/data/apply_option_to_podcasts');
    expect(find.text('Podcasts changed: 2'), findsOneWidget);
  });

  testWidgets('an older server gets an explanation instead of switches', (tester) async {
    await open(tester, answering({}));
    expect(find.byType(Switch), findsNothing);
    expect(find.textContaining('may need an update'), findsOneWidget);
  });
}
