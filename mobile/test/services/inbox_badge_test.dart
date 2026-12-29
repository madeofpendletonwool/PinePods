// The inbox count on the app icon.
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/services/inbox_badge.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('com.pinepods/app_badge');
  final calls = <(String, Object?)>[];
  var granted = true;
  var total = 7;
  var status = 200;

  PinepodsService service() => PinepodsService(
      client: MockClient((_) async => http.Response('{"count": $total}', status)));

  setUp(() {
    calls.clear();
    granted = true;
    total = 7;
    status = 200;
    SharedPreferences.setMockInitialValues({});
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger.setMockMethodCallHandler(channel, (call) async {
      calls.add((call.method, call.arguments));
      return call.method == 'request' ? granted : null;
    });
  });
  tearDown(() => PinepodsService.onInboxMayChange = null);

  test('off by default, and permission is only asked for when it is turned on', () async {
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    await badge.refresh();
    expect(badge.enabled.value, isFalse);
    expect(calls, isEmpty);

    expect(await badge.setEnabled(true), isTrue);
    expect(calls, [('request', null), ('set', 7)]);
  });

  test('it stays on after a restart, without asking again', () async {
    SharedPreferences.setMockInitialValues({'inbox_badge': true});
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    expect(calls, [('set', 7)]);
  });

  test('a refused permission leaves it off', () async {
    granted = false;
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    expect(await badge.setEnabled(true), isFalse);
    expect(badge.enabled.value, isFalse);
    expect(calls, isNot(contains(('set', 7))));
  });

  test('turning it off and signing out clear it', () async {
    SharedPreferences.setMockInitialValues({'inbox_badge': true});
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    await badge.syncAccount(null, null);
    expect(calls.last, ('set', 0));
    calls.clear();
    await badge.refresh();
    expect(calls, isEmpty, reason: 'nobody is signed in');

    await badge.syncAccount('https://pods.example.com', 'key');
    await badge.setEnabled(false);
    expect(calls.last, ('set', 0));
  });

  test('an answer that arrives after signing out is dropped', () async {
    SharedPreferences.setMockInitialValues({'inbox_badge': true});
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    final late = badge.refresh();
    await badge.syncAccount(null, null);
    await late;
    expect(calls.last, ('set', 0));
  });

  test('without an answer the old number stays', () async {
    SharedPreferences.setMockInitialValues({'inbox_badge': true});
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    calls.clear();
    status = 500;
    await badge.refresh();
    expect(calls, isEmpty);
  });

  testWidgets('changes to the inbox update it once, a little later', (tester) async {
    SharedPreferences.setMockInitialValues({'inbox_badge': true});
    final badge = InboxBadge(available: true, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    calls.clear();
    total = 5;
    final other = service()..setCredentials('https://pods.example.com', 'key');
    await other.dismissInbox([(1, false)]);
    await other.dismissInbox([(2, false)]);
    await other.inInbox([(1, false)]);
    expect(calls, isEmpty);
    await tester.pump(const Duration(seconds: 3));
    await tester.pump();
    expect(calls, [('set', 5)]);
  });

  test('never where the icon cannot show one', () async {
    SharedPreferences.setMockInitialValues({'inbox_badge': true});
    final badge = InboxBadge(available: false, service: service());
    await badge.syncAccount('https://pods.example.com', 'key');
    expect(await badge.setEnabled(true), isFalse);
    expect(calls, isEmpty);
  });
}
