import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/widgets/queue_tools.dart';
import 'package:provider/provider.dart';

import '../../support/factories.dart';

class _MockSettingsBloc extends Mock implements SettingsBloc {}

void main() {
  late List<http.Request> sent;
  late int reloads;
  var sortStatus = 200;

  Future<void> pump(WidgetTester tester) async {
    sent = [];
    reloads = 0;
    final settings = _MockSettingsBloc();
    when(() => settings.currentSettings).thenReturn(AppSettings.sensibleDefaults().copyWith(pinepodsUserId: 3));
    final service = PinepodsService(client: MockClient((request) async {
      sent.add(request);
      return http.Response('{"data": []}', request.url.path.endsWith('sort_queue') ? sortStatus : 200);
    }))
      ..setCredentials('https://pods.example.com', 'key-1');
    await tester.pumpWidget(Provider<SettingsBloc>.value(
      value: settings,
      child: MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Scaffold(
          body: QueueSortButton(
            service: service,
            episodes: [buildPinepodsEpisode(episodeId: 1), buildPinepodsEpisode(episodeId: 2)],
            onChanged: () async => reloads++,
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
  }

  Future<void> choose(WidgetTester tester, String label) async {
    await tester.tap(find.byType(QueueSortButton));
    await tester.pumpAndSettle();
    await tester.tap(find.text(label));
    await tester.pumpAndSettle();
  }

  testWidgets('sorting reloads the list and can be undone', (tester) async {
    sortStatus = 200;
    await pump(tester);
    await choose(tester, 'Smart shuffle');
    expect(jsonDecode(sent.single.body)['order'], 'smart_shuffle');
    expect(reloads, 1);

    await tester.tap(find.text('Undo'));
    await tester.pumpAndSettle();
    expect(sent.last.url.path, '/api/data/reorder_queue');
    expect([for (final e in jsonDecode(sent.last.body)['episodes']) e['episode_id']], [1, 2]);
    expect(reloads, 2);
  });

  testWidgets('an old server asks for an update', (tester) async {
    sortStatus = 404;
    await pump(tester);
    await choose(tester, 'Newest first');
    expect(find.textContaining('Update your PinePods server'), findsOneWidget);
    expect(reloads, 0);
  });
}
