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
import 'package:pinepods_mobile/ui/settings/sponsorblock_setting.dart';
import 'package:provider/provider.dart';

class _MockSettingsBloc extends Mock implements SettingsBloc {}

void main() {
  Future<void> pump(WidgetTester tester, Future<http.Response> Function(http.Request) handler) async {
    final bloc = _MockSettingsBloc();
    when(() => bloc.currentSettings).thenReturn(AppSettings.sensibleDefaults().copyWith(
      pinepodsServer: 'https://pods.example.com',
      pinepodsApiKey: 'key-1',
      pinepodsUserId: 3,
    ));
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: Provider<SettingsBloc>.value(
          value: bloc,
          child: SingleChildScrollView(
            child: SponsorBlockSetting(service: PinepodsService(client: MockClient(handler))),
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('turning it on shows the categories, and picking one saves it', (tester) async {
    var stored = {'available': true, 'enabled': false, 'categories': <dynamic>['sponsor']};
    await pump(tester, (request) async {
      if (request.method == 'POST') {
        final body = jsonDecode(request.body) as Map<String, dynamic>;
        stored = {'available': true, 'enabled': body['enabled'], 'categories': body['categories']};
      }
      return http.Response(jsonEncode(stored), 200);
    });
    expect(find.byType(CheckboxListTile), findsNothing);

    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(stored['enabled'], isTrue);
    expect(find.byType(CheckboxListTile), findsNWidgets(9));

    await tester.ensureVisible(find.text('Intros and pauses'));
    await tester.tap(find.text('Intros and pauses'));
    await tester.pumpAndSettle();
    expect(stored['categories'], ['sponsor', 'intro']);
  });

  testWidgets('an older server shows no setting', (tester) async {
    await pump(tester, (_) async => http.Response('', 404));
    expect(find.byType(Switch), findsNothing);
  });

  testWidgets('says when the admin turned it off', (tester) async {
    await pump(tester,
        (_) async => http.Response('{"available": false, "enabled": true, "categories": ["sponsor"]}', 200));
    expect(find.text('SponsorBlock is turned off on this server.'), findsOneWidget);
    expect(tester.widget<Switch>(find.byType(Switch)).onChanged, isNull);
  });
}
