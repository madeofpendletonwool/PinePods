import 'dart:convert';

import 'package:http/http.dart' as http;
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

/// Creates, renews and removes the episode share link behind [ServerProof], with the
/// signed-in account.
class ServerProofLink {
  ServerProofLink(this.settings, {http.Client? client}) : _client = client ?? http.Client();

  final SettingsService settings;
  final http.Client _client;

  /// Share links start at 60 days and can be extended by up to a year.
  static const _initial = Duration(days: 60);
  static const _extension = Duration(days: 300);
  static const _renewBelow = Duration(days: 60);
  static const _timeout = Duration(seconds: 15);

  void attach(ServerConnection connection) {
    connection
      ..createProof = create
      ..removeProof = remove;
  }

  ({String server, String apiKey, int userId})? get _account {
    final server = settings.pinepodsServer;
    final apiKey = settings.pinepodsApiKey;
    final userId = settings.pinepodsUserId;
    if (server == null || apiKey == null || userId == null) return null;
    return (server: ServerConnection.normalize(server), apiKey: apiKey, userId: userId);
  }

  /// [current] renewed if the server still has it, otherwise a new link. Null when there
  /// is no account or no episode to make a link for.
  Future<ServerProof?> create(ServerProof? current) async {
    final account = _account;
    if (account == null) return null;

    if (current != null) {
      final episode = await _read(account.server, current.key);
      if (episode != null) {
        var expires = current.expires;
        if (expires.difference(DateTime.now()) < _renewBelow && await _extend(account, current.key)) {
          expires = expires.add(_extension);
        }
        return ServerProof(key: current.key, digests: ServerProof.digestsOf(current.key, episode), expires: expires);
      }
    }

    final service = PinepodsService(client: _client)..setCredentials(account.server, account.apiKey);
    final recent = await service.getRecentEpisodes(account.userId, limit: 10);
    var candidates = recent.episodes.where((e) => !e.isYoutube);
    if (candidates.isEmpty) {
      candidates = (await service.getUserHistoryPaged(account.userId, limit: 10)).episodes.where((e) => !e.isYoutube);
    }
    if (candidates.isEmpty) return null;

    final shared = await _client.post(
      Uri.parse('${account.server}/api/data/share_episode/${candidates.first.episodeId}'),
      headers: {'Api-Key': account.apiKey},
    ).timeout(_timeout);
    if (shared.statusCode != 200) return null;
    final key = jsonDecode(shared.body)['url_key'];
    if (key is! String || key.isEmpty) return null;
    final episode = await _read(account.server, key);
    if (episode == null) return null;
    var expires = DateTime.now().add(_initial);
    if (await _extend(account, key)) expires = expires.add(_extension);
    return ServerProof(key: key, digests: ServerProof.digestsOf(key, episode), expires: expires);
  }

  Future<void> remove(ServerProof proof) async {
    final account = _account;
    if (account == null) return;
    await _client
        .delete(
          Uri.parse('${account.server}/api/data/delete_shared_link'),
          headers: {'Api-Key': account.apiKey, 'Content-Type': 'application/json'},
          body: jsonEncode({'share_code': proof.key}),
        )
        .timeout(_timeout);
  }

  /// The linked episode; null when the server doesn't know the link.
  Future<Map<dynamic, dynamic>?> _read(String server, String key) async {
    final response = await _client.get(Uri.parse('$server/api/data/episode_by_url/$key')).timeout(_timeout);
    if (response.statusCode == 404) return null;
    if (response.statusCode != 200) throw http.ClientException('HTTP ${response.statusCode}');
    final episode = jsonDecode(utf8.decode(response.bodyBytes))['episode'];
    return episode is Map ? episode : null;
  }

  Future<bool> _extend(({String server, String apiKey, int userId}) account, String key) async {
    final response = await _client
        .put(
          Uri.parse('${account.server}/api/data/extend_shared_link'),
          headers: {'Api-Key': account.apiKey, 'Content-Type': 'application/json'},
          body: jsonEncode({'share_code': key, 'days': _extension.inDays}),
        )
        .timeout(_timeout);
    return response.statusCode == 200;
  }
}
