import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/services/carplay/carplay_artwork.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';

import '../../support/http_servers.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('only artwork on a server that needs headers is fetched first', () async {
    final dir = await Directory.systemTemp.createTemp('carplay');
    final connection = await testConnection(server: 'https://pods.example.com');
    final fetched = <String>[];
    final artwork = CarPlayArtwork(
      connection: connection,
      client: MockClient((r) async {
        fetched.add('${r.url}');
        return http.Response.bytes([1, 2], 200);
      }),
      directory: () async => dir,
    );
    const own = 'https://pods.example.com/api/local-media/1';
    const cdn = 'https://cdn.example/a.jpg';

    await artwork.prefetch([own, cdn, null]);
    expect(artwork.image(own), own);
    expect(fetched, isEmpty);

    await connection.setHeaders(const [ServerHeader('X-Auth', 'v')]);
    expect(artwork.image(own), isNull);
    await artwork.prefetch([own, cdn, null, own]);
    expect(fetched, [own]);
    expect(artwork.image(cdn), cdn);
    expect(File(artwork.image(own)!.replaceFirst('file://', '')).readAsBytesSync(), [1, 2]);

    connection.dispose();
    await dir.delete(recursive: true);
  });
}
