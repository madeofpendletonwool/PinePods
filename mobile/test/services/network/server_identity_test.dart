import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';

import '../../support/http_servers.dart';

void main() {
  const headers = [ServerHeader('X-Auth', 'hunter2')];
  late RecordingServer server;

  setUp(() async => server = await RecordingServer.start(pinepods()));
  tearDown(() => server.stop());

  Future<AddressCheck> check({String proof = 'link', bool confirmed = false}) =>
      checkAddress(server.address, proof: proofFor(proof), headers: headers, confirmed: confirmed);

  test('the server that made the link passes, without being sent any credentials', () async {
    expect(await check(), AddressCheck.ok);
    expect(server.requests, hasLength(2));
    for (final r in server.requests) {
      expect(r.headers.keys, isNot(anyOf(contains('x-auth'), contains('api-key'))));
    }
  });

  test('another PinePods server does not', () async {
    server.handler = pinepods(key: 'theirs');
    expect(await check(), AddressCheck.differentServer);
  });

  test('a server that accepts any link does not', () async {
    server.handler = (r) => pinepods(key: r.uri.pathSegments.last, title: 'x')(r);
    expect(
        await checkAddress(server.address,
            proof: ServerProof(
                key: 'link', digests: ServerProof.digestsOf('link', {'podcastname': 'A', 'episodetitle': 'B'}), expires: DateTime(2030))),
        AddressCheck.differentServer);
  });

  test('a corrected title still matches', () async {
    server.handler = pinepods(title: 'Episode (fixed)');
    expect(await check(), AddressCheck.ok);
  });

  test('plain http is never trusted for having been right before', () async {
    server.handler = pinepods(key: 'theirs');
    expect(await check(confirmed: true), AddressCheck.differentServer);
  });

  test('something else over http does not get the headers', () async {
    server.handler = (r) => r.response..statusCode = 403;
    expect(await check(), AddressCheck.notPinepods);
    expect(server.requests.single.headers.keys, isNot(contains('x-auth')));
  });

  test('a redirect is not followed', () async {
    final other = await RecordingServer.start(pinepods());
    server.handler = (r) => r.response.redirect(Uri.parse('${other.address}${r.uri}'));
    expect(await check(), AddressCheck.notPinepods);
    expect(other.requests, isEmpty);
    await other.stop();
  });

  test('nothing there, or nothing in time, is unreachable', () async {
    server.handler = (r) => Future<void>.delayed(const Duration(seconds: 2));
    expect(await checkAddress(server.address, timeout: const Duration(milliseconds: 200)), AddressCheck.unreachable);
    await server.stop();
    expect(await check(), AddressCheck.unreachable);
  });

  test('without a link to ask for, a PinePods server is unconfirmed', () async {
    expect(await checkAddress(server.address), AddressCheck.unconfirmed);
  });

  test('the stored check survives, and unreadable ones are ignored', () {
    final proof = ServerProof.decode(proofFor('k').encode())!;
    expect(proof.key, 'k');
    expect(proof.matches({'episode': linkedEpisode()}), isTrue);
    expect(proof.matches({'episode': null}), isFalse);
    expect(proof.matches('x'), isFalse);
    expect(ServerProof.decode('{}'), isNull);
  });
}
