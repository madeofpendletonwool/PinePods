import 'dart:io';

import 'package:connectivity_plus/connectivity_plus.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../support/http_servers.dart';

const home = 'http://192.168.1.5:8040';
const away = 'https://pods.example.com';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  late Map<String, AddressCheck> answers;
  late Map<String, Duration> delays;
  late List<String> checked;
  late DateTime now;
  late Set<String> network;
  final open = <ServerConnection>[];

  Future<AddressCheck> checker(String address,
      {ServerProof? proof, List<ServerHeader> headers = const [], bool confirmed = false}) async {
    checked.add(address);
    final answer = answers[address]!;
    await Future<void>.delayed(delays[address] ?? Duration.zero);
    return answer;
  }

  Future<ServerConnection> connect({
    String server = away,
    String? alternate = home,
    Map<String, Object> prefs = const {'pinepods_server_prefer_alternate': true},
    List<ConnectivityResult> connectivity = const [ConnectivityResult.wifi],
    ServerProof? proof,
  }) async {
    final c = await testConnection(
      server: server,
      alternate: alternate,
      checker: checker,
      prefs: prefs,
      connectivity: connectivity,
      proof: proof ?? proofFor('k'),
      localAddresses: () async => network,
      clock: () => now,
    );
    open.add(c);
    await c.recheck();
    return c;
  }

  setUp(() {
    answers = {home: AddressCheck.ok, away: AddressCheck.ok};
    delays = {};
    checked = [];
    now = DateTime(2026, 6, 1);
    network = {'en0|192.168.1.2'};
  });

  tearDown(() {
    for (final c in open) {
      c.dispose();
    }
    open.clear();
  });

  Future<String> routed(ServerConnection c) async => (await c.route(Uri.parse('$away/api/x'))).url.toString();

  test('with one address nothing is ever checked', () async {
    final c = await connect(alternate: null);
    c.networkChanged();
    expect(await routed(c), '$away/api/x');
    expect(checked, isEmpty);
    expect(c.isRouted, isFalse);
  });

  test('the preferred address is used when it answers', () async {
    final c = await connect();
    expect(c.activeAddress, home);
    expect(await routed(c), '$home/api/x');
    expect(checked, [home]);
  });

  test('otherwise the other one is, and the app returns once the preferred is back', () async {
    answers[home] = AddressCheck.unreachable;
    final c = await connect();
    expect(await routed(c), '$away/api/x');

    answers[home] = AddressCheck.ok;
    c.networkChanged();
    await c.recheck();
    expect(await routed(c), '$home/api/x');
    expect(c.server, away, reason: 'what the app stores never changes');
  });

  test('a preferred address that is only slow takes over when it answers', () async {
    delays[home] = const Duration(milliseconds: 1900);
    final c = await connect();
    expect(c.activeAddress, away);
    await Future<void>.delayed(const Duration(milliseconds: 700));
    expect(c.activeAddress, home);
  });

  test('after a network change a plain http address is not used until checked again', () async {
    final c = await connect();
    answers[home] = AddressCheck.differentServer;
    delays[home] = const Duration(milliseconds: 50);
    c.networkChanged();
    expect(c.activeAddress, isNull);
    expect(await routed(c), '$away/api/x');
  });

  test('a network change the system did not report is noticed on use', () async {
    final c = await connect();
    network = {'en0|192.168.1.77'};
    answers[home] = AddressCheck.differentServer;
    now = now.add(const Duration(seconds: 11));
    expect(await routed(c), '$away/api/x');
  });

  test('an address is not checked again while nothing changes', () async {
    final c = await connect();
    for (var i = 0; i < 20; i++) {
      now = now.add(const Duration(seconds: 10));
      await routed(c);
    }
    expect(checked, [home]);
    now = now.add(const Duration(minutes: 5));
    await routed(c);
    expect(checked, [home, home]);
  });

  test('when neither can be used, requests fail like being offline', () async {
    answers = {home: AddressCheck.unreachable, away: AddressCheck.unreachable};
    final c = await connect();
    await expectLater(routed(c), throwsA(isA<SocketException>()));
    expect(c.needsConfirmation, isFalse);
  });

  test('the preferred address can be left alone on mobile data', () async {
    final prefs = {'pinepods_server_prefer_alternate': true, 'pinepods_server_preferred_local_only': true};
    final c = await connect(prefs: prefs, connectivity: [ConnectivityResult.mobile]);
    expect(c.activeAddress, away);
    expect(checked, [away]);

    final vpn = await connect(prefs: prefs, connectivity: [ConnectivityResult.mobile, ConnectivityResult.vpn]);
    expect(vpn.activeAddress, home);
  });

  test('an unconfirmed server waits for the user, who can accept it', () async {
    answers = {home: AddressCheck.differentServer, away: AddressCheck.unreachable};
    final c = await connect();
    expect(c.needsConfirmation, isTrue);
    await c.trust(home);
    expect(await routed(c), '$home/api/x');
    expect(c.proof, isNull);
  });

  test('a second address is refused when it is something else', () async {
    final c = await connect(alternate: null);
    for (final bad in [AddressCheck.notPinepods, AddressCheck.differentServer]) {
      answers[home] = bad;
      expect(await c.setAlternate(home), bad);
      expect(c.alternate, isNull);
    }
    answers[home] = AddressCheck.unreachable;
    expect(await c.setAlternate('$home/'), AddressCheck.unreachable);
    expect(c.alternate, home);
    expect(c.activeAddress, away);
  });

  test('concurrent requests share one check', () async {
    final c = await connect();
    checked.clear();
    delays[home] = const Duration(milliseconds: 30);
    c.networkChanged();
    await Future.wait([for (var i = 0; i < 10; i++) routed(c)]);
    expect(checked.length, lessThanOrEqualTo(2));
  });

  test('signing out forgets the headers, the second address and the link', () async {
    final c = await connect();
    await c.setHeaders(const [ServerHeader('X-Auth', 'v')]);
    c.setServer(null);
    await pumpEventQueue();
    expect(c.headers, isEmpty);
    expect((c.alternate, c.proof), (null, null));
    expect(await const FlutterSecureStorage().readAll(), isEmpty);
    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getKeys().where((k) => k.contains('alternate') || k.contains('confirmed')), isEmpty);
  });

  test('header values go to secure storage only', () async {
    final c = await connect();
    await c.setHeaders(const [ServerHeader('X-Auth', 'hunter2')]);
    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getKeys().map((k) => '${prefs.get(k)}').join(), isNot(contains('hunter2')));
    expect((await const FlutterSecureStorage().readAll()).values.join(), contains('hunter2'));
  });

  test('before signing in, headers go to the address being signed in to and no other', () async {
    final c = await testConnection();
    open.add(c);
    await c.setHeaders(const [ServerHeader('X-Auth', 'v')]);
    expect(c.isServerAddress('$away/api'), isFalse);
    c.setSignInServer('$away/');
    expect((await c.route(Uri.parse('$away/api'))).headers.single.name, 'X-Auth');
    c.setSignInServer('https://other.example');
    expect(c.isServerAddress('$away/api'), isFalse);
  });

  test('links to share use the address that works outside', () async {
    final c = await connect(server: home, alternate: away, prefs: const {});
    expect(c.publicAddress, away);
  });

  test('the native players are told which address to use', () async {
    final sent = <Map<dynamic, dynamic>>[];
    const channel = MethodChannel('com.pinepods/server_connection');
    final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async => sent.add(call.arguments as Map));
    final c = await connect();
    await c.setHeaders(const [ServerHeader('X-Auth', 'v')]);
    await pumpEventQueue();
    expect(sent.last, {
      'addresses': [away, home],
      'active': home,
      'headers': {'X-Auth': 'v'},
      'routed': true,
    });
    messenger.setMockMethodCallHandler(channel, null);
  });

  test('only plain server addresses are accepted', () {
    expect(ServerConnection.parseAddress(' https://a.example/app/ '), 'https://a.example/app');
    for (final bad in ['a.example', 'ftp://a.example', 'https://', 'https://u:p@a.example', 'https://a.example?x=1']) {
      expect(ServerConnection.parseAddress(bad), isNull, reason: bad);
    }
  });
}
