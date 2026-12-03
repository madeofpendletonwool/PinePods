import 'package:flutter/foundation.dart';
import 'package:pinepods_mobile/services/pinepods/login_service.dart';

/// What the server has turned on: the search service (podcast search) and PodPeopleDB.
/// Read from `/api/data/config`; servers that don't say have both on.
@immutable
class ServerFeatures {
  final bool search;
  final bool people;

  const ServerFeatures({this.search = true, this.people = true});

  static final ValueNotifier<ServerFeatures> current = ValueNotifier(
    const ServerFeatures(),
  );

  /// Re-read the server's settings. Keeps the last known value when the server can't be reached.
  static Future<void> refresh(String? server, String? apiKey) async {
    if (server == null || server.isEmpty || apiKey == null || apiKey.isEmpty) {
      current.value = const ServerFeatures();
      return;
    }
    final config = await PinepodsLoginService.getApiConfig(server, apiKey);
    if (config == null) return;
    final next = ServerFeatures(
      search: config.searchEnabled,
      people: config.peopleEnabled,
    );
    if (next.search != current.value.search ||
        next.people != current.value.people) {
      current.value = next;
    }
  }
}
