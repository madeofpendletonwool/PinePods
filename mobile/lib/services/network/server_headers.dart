import 'dart:convert';

import 'package:flutter/foundation.dart';

/// A header the user wants sent with every request to their own server, e.g. a
/// Cloudflare Access service token. The value is a secret.
@immutable
class ServerHeader {
  const ServerHeader(this.name, this.value);

  final String name;
  final String value;

  /// Never prints the value.
  @override
  String toString() => 'ServerHeader($name)';

  static String encodeAll(List<ServerHeader> headers) =>
      jsonEncode([for (final h in headers) {'name': h.name, 'value': h.value}]);

  /// Headers from [encodeAll]; anything unreadable or no longer allowed is dropped.
  static List<ServerHeader> decodeAll(String? json) {
    if (json == null || json.isEmpty) return const [];
    try {
      return [
        for (final item in jsonDecode(json) as List)
          if (item is Map && item['name'] is String && item['value'] is String)
            if (checkHeaderName(item['name'] as String) == null && checkHeaderValue(item['value'] as String) == null)
              ServerHeader(item['name'] as String, item['value'] as String),
      ];
    } catch (_) {
      return const [];
    }
  }
}

enum HeaderProblem { emptyName, invalidName, reservedName, emptyValue, invalidValue, tooLong }

/// Headers the app or HTTP itself sets. Overriding one would break requests.
const _reservedHeaders = {
  'accept-encoding',
  'api-key',
  'authorization',
  'connection',
  'content-encoding',
  'content-length',
  'content-type',
  'expect',
  'host',
  'if-range',
  'keep-alive',
  'range',
  'te',
  'trailer',
  'transfer-encoding',
  'upgrade',
  'user-agent',
};

const _reservedPrefixes = ['proxy-', 'sec-'];

const _maxValueLength = 8192;

final _token = RegExp(r"^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$");
final _visibleAscii = RegExp(r'^[\x20-\x7E]+$');

/// What is wrong with [name] as a custom header name, or null.
HeaderProblem? checkHeaderName(String name) {
  if (name.isEmpty) return HeaderProblem.emptyName;
  if (name.length > 256) return HeaderProblem.tooLong;
  if (!_token.hasMatch(name)) return HeaderProblem.invalidName;
  final lower = name.toLowerCase();
  if (_reservedHeaders.contains(lower) || _reservedPrefixes.any(lower.startsWith)) {
    return HeaderProblem.reservedName;
  }
  return null;
}

/// What is wrong with [value] as a custom header value, or null.
HeaderProblem? checkHeaderValue(String value) {
  if (value.trim().isEmpty) return HeaderProblem.emptyValue;
  if (value.length > _maxValueLength) return HeaderProblem.tooLong;
  if (!_visibleAscii.hasMatch(value)) return HeaderProblem.invalidValue;
  return null;
}
