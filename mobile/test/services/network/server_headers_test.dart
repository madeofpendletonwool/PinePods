import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';

void main() {
  test('ordinary access-proxy headers are allowed', () {
    for (final name in ['CF-Access-Client-Id', 'CF-Access-Client-Secret', 'P-Access-Token', 'X-Auth', 'Cookie']) {
      expect(checkHeaderName(name), isNull, reason: name);
    }
    expect(checkHeaderValue('abc.def=123; x y'), isNull);
  });

  test('names that are not header names are refused', () {
    expect(checkHeaderName(''), HeaderProblem.emptyName);
    for (final name in ['two words', 'a:b', 'a\r\nHost', 'ä', '(x)', 'x\u0000']) {
      expect(checkHeaderName(name), HeaderProblem.invalidName, reason: name);
    }
    expect(checkHeaderName('x' * 300), HeaderProblem.tooLong);
  });

  test('headers the app or HTTP needs cannot be overridden, in any case', () {
    for (final name in [
      'Api-Key', 'API-KEY', 'host', 'Content-Length', 'Transfer-Encoding', 'Range', 'Authorization', 'Connection',
      'Upgrade', 'Sec-WebSocket-Key', 'Proxy-Authorization', 'User-Agent', 'Content-Type',
    ]) {
      expect(checkHeaderName(name), HeaderProblem.reservedName, reason: name);
    }
  });

  test('values that could break out of the header are refused', () {
    expect(checkHeaderValue(' '), HeaderProblem.emptyValue);
    for (final value in ['a\r\nX: y', 'a\nb', 'tab\there', 'é', '\u007f']) {
      expect(checkHeaderValue(value), HeaderProblem.invalidValue);
    }
    expect(checkHeaderValue('x' * 9000), HeaderProblem.tooLong);
  });

  test('stored headers survive, and anything invalid in storage is dropped', () {
    final headers = ServerHeader.decodeAll(ServerHeader.encodeAll(const [ServerHeader('X-Auth', 'v')]));
    expect((headers.single.name, headers.single.value), ('X-Auth', 'v'));
    expect(ServerHeader.decodeAll('[{"name":"Host","value":"evil"},{"name":"X","value":"a\\nb"},{"name":"X-Ok","value":"1"}]')
        .single.name, 'X-Ok');
    expect(ServerHeader.decodeAll('not json'), isEmpty);
    expect(ServerHeader.decodeAll(null), isEmpty);
  });

  test('printing a header does not show its value', () {
    expect('${const ServerHeader('X-Auth', 'hunter2')}', isNot(contains('hunter2')));
  });
}
