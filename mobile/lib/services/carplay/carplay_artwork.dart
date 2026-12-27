import 'dart:async';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:http/http.dart' as http;
import 'package:path/path.dart' show join;
import 'package:path_provider/path_provider.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';

/// Pictures for the CarPlay lists. The CarPlay plugin fetches them itself and can't send
/// custom headers or follow a change of address, so artwork on the user's server is
/// fetched here first and handed over as files.
class CarPlayArtwork {
  CarPlayArtwork({ServerConnection? connection, http.Client? client, Future<Directory> Function()? directory})
      : _connection = connection ?? ServerConnection.instance,
        _client = client ?? http.Client(),
        _directory = directory ?? getTemporaryDirectory;

  final ServerConnection _connection;
  final http.Client _client;
  final Future<Directory> Function() _directory;
  final Map<String, String> _files = {};

  bool _needsFetch(String? url) =>
      url != null && url.isNotEmpty && _connection.isRouted && _connection.isServerAddress(url);

  /// What to hand CarPlay for [url]; null while server artwork isn't available.
  String? image(String? url) => _needsFetch(url) ? _files[url] : url;

  /// Get the server's own artwork among [urls] ready, for a few seconds at most.
  Future<void> prefetch(Iterable<String?> urls) async {
    final wanted = urls.where(_needsFetch).cast<String>().toSet().where((u) => !_files.containsKey(u));
    if (wanted.isEmpty) return;
    await Future.wait(wanted.map(_fetch)).timeout(const Duration(seconds: 6), onTimeout: () => const []);
  }

  Future<void> _fetch(String url) async {
    try {
      final response = await _client.get(Uri.parse(url)).timeout(const Duration(seconds: 15));
      if (response.statusCode != 200 || response.bodyBytes.isEmpty) return;
      final file = File(join((await _directory()).path, 'carplay-${sha256.convert(url.codeUnits)}'));
      await file.writeAsBytes(response.bodyBytes);
      _files[url] = 'file://${file.path}';
    } catch (_) {
      // The list shows without this picture.
    }
  }
}
