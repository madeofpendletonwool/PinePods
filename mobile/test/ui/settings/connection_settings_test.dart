import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:pinepods_mobile/ui/settings/server_addresses_section.dart';
import 'package:pinepods_mobile/ui/widgets/custom_headers_section.dart';

import '../../support/http_servers.dart';

const _server = 'https://pods.example.com';
const _local = 'http://192.168.1.5:8040';

void main() {
  late ServerConnection connection;
  var answer = AddressCheck.ok;
  final l = L.current;

  Future<AddressCheck> checker(String address,
          {ServerProof? proof, List<ServerHeader> headers = const [], bool confirmed = false}) async =>
      address == _local ? answer : AddressCheck.ok;

  setUp(() async {
    answer = AddressCheck.ok;
    connection = await testConnection(server: _server, checker: checker, proof: proofFor('k'));
  });
  tearDown(() => connection.dispose());

  Future<void> show(WidgetTester tester, Widget child) => tester.pumpWidget(MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Scaffold(body: SingleChildScrollView(child: child)),
      ));

  Future<void> fill(WidgetTester tester, String name, String value) async {
    await tester.enterText(find.byType(TextFormField).first, name);
    await tester.enterText(find.byType(TextFormField).last, value);
    await tester.tap(find.text(l.save));
    await tester.pumpAndSettle();
  }

  testWidgets('a header is added, masked, renamed with its value kept, and removed', (tester) async {
    await show(tester, CustomHeadersSection(connection: connection));
    await tester.tap(find.text(l.add_header));
    await tester.pumpAndSettle();
    expect(tester.widget<EditableText>(find.byType(EditableText).last).obscureText, isTrue);

    await fill(tester, 'Api-Key', 'hunter2');
    expect(find.text(l.header_name_reserved), findsOneWidget);
    await fill(tester, 'X-Auth', '');
    expect(find.text(l.header_value_required), findsOneWidget);
    await fill(tester, 'X-Auth', ' hunter2 ');
    expect(connection.headers.single.value, 'hunter2');
    expect(find.text('X-Auth'), findsOneWidget);
    expect(find.textContaining('hunter2'), findsNothing);

    await tester.tap(find.byTooltip(l.edit_header));
    await tester.pumpAndSettle();
    expect(find.textContaining('hunter2'), findsNothing);
    await fill(tester, 'X-Token', '');
    expect((connection.headers.single.name, connection.headers.single.value), ('X-Token', 'hunter2'));

    await tester.tap(find.text(l.add_header));
    await tester.pumpAndSettle();
    await fill(tester, 'x-token', 'v');
    expect(find.text(l.header_name_duplicate), findsOneWidget);
    await tester.tap(find.text(l.cancel_button_label));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip(l.remove));
    await tester.pumpAndSettle();
    expect(connection.headers, isEmpty);
  });

  Future<void> addAddress(WidgetTester tester, String address) async {
    await tester.tap(find.text(l.add));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextFormField), address);
    await tester.tap(find.text(l.save));
    await tester.pumpAndSettle();
  }

  testWidgets('a second address is checked, saved and shown', (tester) async {
    await show(tester, ServerAddressesSection(connection: connection));
    await addAddress(tester, _server);
    expect(find.text(l.address_same_as_sign_in), findsOneWidget);
    await tester.enterText(find.byType(TextFormField), '$_local/');
    await tester.tap(find.text(l.save));
    await tester.pumpAndSettle();
    expect(connection.alternate, _local);
    expect(find.text('$_server\n${l.address_in_use}'), findsOneWidget);

    await tester.tap(find.text(l.preferred_address_local_only));
    await tester.tap(find.byType(Switch));
    await tester.pumpAndSettle();
    expect(connection.preferredLocalOnly, isTrue);

    await tester.tap(find.byTooltip(l.remove));
    await tester.pumpAndSettle();
    expect(connection.alternate, isNull);
    // Let the check's head start for the preferred address run out.
    await tester.pump(const Duration(seconds: 2));
  });

  testWidgets('someone else\'s server is not saved', (tester) async {
    answer = AddressCheck.differentServer;
    await show(tester, ServerAddressesSection(connection: connection));
    await addAddress(tester, _local);
    expect(connection.alternate, isNull);
    expect(find.text(l.address_different_server), findsOneWidget);
  });
}
