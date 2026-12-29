import 'package:flutter/foundation.dart';
import 'package:pinepods_mobile/services/pinepods/login_service.dart';

/// What the server has turned on: the search service (podcast search), PodPeopleDB, plugins and
/// downloads to the server. Servers that don't say have everything but plugins on.
@immutable
class ServerFeatures {
  final bool search;
  final bool people;
  final bool plugins;

  /// Whether the admin lets people download episodes to the server.
  final bool serverDownloads;

  const ServerFeatures({
    this.search = true,
    this.people = true,
    this.plugins = false,
    this.serverDownloads = true,
  });

  static final ValueNotifier<ServerFeatures> current = ValueNotifier(
    const ServerFeatures(),
  );

  /// Re-read the server's settings. Keeps the last known value when the server can't be reached.
  static Future<void> refresh(String? server, String? apiKey) async {
    if (server == null || server.isEmpty || apiKey == null || apiKey.isEmpty) {
      current.value = const ServerFeatures();
      return;
    }
    final (config, downloads) = await (
      PinepodsLoginService.getApiConfig(server, apiKey),
      PinepodsLoginService.serverDownloadsEnabled(server, apiKey),
    ).wait;
    if (config == null) return;
    final next = ServerFeatures(
      search: config.searchEnabled,
      people: config.peopleEnabled,
      plugins: config.pluginsEnabled,
      serverDownloads: downloads ?? current.value.serverDownloads,
    );
    if (next.search != current.value.search ||
        next.people != current.value.people ||
        next.plugins != current.value.plugins ||
        next.serverDownloads != current.value.serverDownloads) {
      current.value = next;
    }
  }
}
