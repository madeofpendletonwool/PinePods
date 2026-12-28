// Whether a podcast is searched by meaning, where an admin leaves that to its listeners.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

void main() {
  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) {
    return PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key-1');
  }

  test('there is only a choice where the server offers one', () async {
    Future<bool?> read(String body, [int status = 200]) =>
        serviceWith((_) async => http.Response(body, status)).getPodcastSemanticSearch(7);

    expect(await read('{"available": true, "enabled": true}'), isTrue);
    expect(await read('{"available": true, "enabled": false}'), isFalse);
    expect(await read('{"available": false, "enabled": true}'), isNull);
    expect(await read('not found', 404), isNull, reason: 'an older server');
  });

  test('reads and saves one podcast', () async {
    final sent = <http.Request>[];
    final service = serviceWith((request) async {
      sent.add(request);
      return http.Response('{"available": true, "enabled": true}', 200);
    });

    await service.getPodcastSemanticSearch(7);
    expect(sent.single.url.toString(), 'https://pods.example.com/api/data/podcast_semantic_search?podcast_id=7');
    expect(await service.setPodcastSemanticSearch(7, false), isTrue);
    expect(sent.last.method, 'POST');
    expect(jsonDecode(sent.last.body), {'podcast_id': 7, 'enabled': false});
  });
}
