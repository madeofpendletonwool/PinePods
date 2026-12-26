import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/services/network/server_http_client.dart';

/// What the app knows that only its own server can answer: the key of an episode
/// share link this device created there, and digests of what the link returns.
///
/// Share links are public by design, so asking for one needs no credentials, and
/// its key is a random UUID no other server has.
@immutable
class ServerProof {
  const ServerProof({required this.key, required this.digests, required this.expires});

  final String key;
  final List<String> digests;
  final DateTime expires;

  static const _fields = ['podcastname', 'episodetitle', 'episodeurl', 'episodepubdate'];

  static List<String> digestsOf(String key, Map<dynamic, dynamic> episode) => [
        for (final field in _fields)
          if (episode[field] is String && (episode[field] as String).isNotEmpty)
            sha256.convert(utf8.encode('$key|$field|${episode[field]}')).toString(),
      ];

  /// Whether [body] is this link's episode. Two matching details are enough, so a
  /// publisher correcting a title doesn't look like a different server.
  bool matches(Object? body) {
    final episode = body is Map ? body['episode'] : null;
    if (episode is! Map) return false;
    return digestsOf(key, episode).where(digests.contains).length >= 2;
  }

  String encode() => jsonEncode({'key': key, 'digests': digests, 'expires': expires.millisecondsSinceEpoch});

  static ServerProof? decode(String? json) {
    if (json == null || json.isEmpty) return null;
    try {
      final map = jsonDecode(json) as Map;
      return ServerProof(
        key: map['key'] as String,
        digests: (map['digests'] as List).cast<String>(),
        expires: DateTime.fromMillisecondsSinceEpoch(map['expires'] as int),
      );
    } catch (_) {
      return null;
    }
  }
}

enum AddressCheck {
  /// It is the user's server.
  ok,

  /// Nothing answered, or not in time.
  unreachable,

  /// Something answered that isn't PinePods.
  notPinepods,

  /// A PinePods server that doesn't know this device's share link.
  differentServer,

  /// A PinePods server, but there's nothing to tell whether it is the user's.
  unconfirmed,
}

/// Checks who answers at [address] without sending the API key.
///
/// The custom [headers] are held back as well, unless the address is https and
/// something other than PinePods (an access proxy) answered: the certificate has
/// then shown it is the host the user entered. [confirmed] says an https address
/// has passed the full check before; its certificate vouches for it since.
Future<AddressCheck> checkAddress(
  String address, {
  ServerProof? proof,
  List<ServerHeader> headers = const [],
  bool confirmed = false,
  Duration timeout = const Duration(seconds: 5),
  HttpClient Function() createClient = rawHttpClient,
}) async {
  final secure = address.startsWith('https://');
  final client = createClient()..connectionTimeout = timeout;
  var sent = const <ServerHeader>[];

  Future<({int status, Object? body})> get(String path) async {
    final request = await client.getUrl(Uri.parse('$address$path'));
    request.followRedirects = false;
    for (final h in sent) {
      request.headers.set(h.name, h.value);
    }
    final response = await request.close();
    final bytes = <int>[];
    await for (final chunk in response) {
      bytes.addAll(chunk);
      if (bytes.length > 1024 * 1024) break;
    }
    Object? body;
    try {
      body = jsonDecode(utf8.decode(bytes));
    } on FormatException {
      body = null;
    }
    return (status: response.statusCode, body: body);
  }

  bool isPinepods(({int status, Object? body}) r) =>
      r.status == 200 && r.body is Map && (r.body as Map)['pinepods_instance'] == true;

  Future<AddressCheck> run() async {
    var answer = await get('/api/pinepods_check');
    if (!isPinepods(answer) && secure && headers.isNotEmpty) {
      sent = headers;
      answer = await get('/api/pinepods_check');
    }
    if (!isPinepods(answer)) {
      return answer.status >= 500 ? AddressCheck.unreachable : AddressCheck.notPinepods;
    }
    if (secure && confirmed) return AddressCheck.ok;
    if (proof == null) return AddressCheck.unconfirmed;

    final link = await get('/api/data/episode_by_url/${Uri.encodeComponent(proof.key)}');
    if (link.status == 200) {
      return proof.matches(link.body) ? AddressCheck.ok : AddressCheck.differentServer;
    }
    return link.status == 404 ? AddressCheck.differentServer : AddressCheck.unreachable;
  }

  try {
    return await run().timeout(timeout);
  } on Exception {
    return AddressCheck.unreachable;
  } finally {
    client.close(force: true);
  }
}
