import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:pinepods_mobile/services/network/server_proof_link.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/http_servers.dart';

class _MockSettings extends Mock implements SettingsService {}

void main() {
  late List<http.Request> requests;
  late bool known;
  late ServerProofLink link;

  setUp(() {
    requests = [];
    known = true;
    final settings = _MockSettings();
    when(() => settings.pinepodsServer).thenReturn('https://pods.example.com/');
    when(() => settings.pinepodsApiKey).thenReturn('k');
    when(() => settings.pinepodsUserId).thenReturn(7);
    link = ServerProofLink(settings, client: MockClient((request) async {
      requests.add(request);
      final path = request.url.path;
      if (path.startsWith('/api/data/return_episodes/')) {
        return http.Response(
            jsonEncode({
              'episodes': [
                {...linkedEpisode(), 'episodeid': 1, 'is_youtube': true},
                {...linkedEpisode(), 'episodeid': 42},
              ],
            }),
            200);
      }
      if (path == '/api/data/share_episode/42') return http.Response('{"url_key":"new"}', 200);
      if (path.startsWith('/api/data/episode_by_url/')) {
        return known || path.endsWith('/new')
            ? http.Response(jsonEncode({'episode': linkedEpisode()}), 200)
            : http.Response('', 404);
      }
      return http.Response('{}', 200);
    }));
  });

  test('a link is made for a podcast episode and lasts most of a year', () async {
    final proof = (await link.create(null))!;
    expect(proof.key, 'new');
    expect(proof.matches({'episode': linkedEpisode()}), isTrue);
    expect(proof.expires.difference(DateTime.now()).inDays, greaterThan(300));
    expect(jsonDecode(requests.last.body), {'share_code': 'new', 'days': 300});
  });

  test('a link the server still has is kept, and extended near its end', () async {
    expect((await link.create(proofFor('old')))!.key, 'old');
    expect(requests, hasLength(1));

    final ending = ServerProof(key: 'old', digests: const [], expires: DateTime.now().add(const Duration(days: 10)));
    final renewed = (await link.create(ending))!;
    expect(renewed.key, 'old');
    expect(renewed.expires.difference(DateTime.now()).inDays, greaterThan(300));
  });

  test('a link the server lost is replaced', () async {
    known = false;
    expect((await link.create(proofFor('old')))!.key, 'new');
  });

  test('removing takes the link off the server', () async {
    await link.remove(proofFor('old'));
    expect((requests.single.method, requests.single.url.path), ('DELETE', '/api/data/delete_shared_link'));
  });
}
