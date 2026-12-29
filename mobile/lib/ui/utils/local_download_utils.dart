// lib/ui/utils/local_download_utils.dart
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:pinepods_mobile/core/download_presence.dart';
import 'package:pinepods_mobile/core/utils.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/auto_download/mirror_download_service.dart';
import 'package:pinepods_mobile/services/auto_download/queue_download_service.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/services/logging/app_logger.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Utility class for managing local downloads of PinePods episodes
class LocalDownloadUtils {
  static final Map<String, bool> _localDownloadStatusCache = {};

  /// Generate consistent GUID for PinePods episodes for local downloads
  static String generateEpisodeGuid(PinepodsEpisode episode) {
    return 'pinepods_${episode.episodeId}';
  }

  /// Parse the server episode id out of a local-download guid. Handles both the
  /// canonical `pinepods_<id>` format and the legacy `pinepods_<id>_<ts>` one.
  static int episodeIdFromGuid(String guid) {
    if (!guid.startsWith('pinepods_')) return 0;
    final rest = guid.substring('pinepods_'.length);
    return int.tryParse(rest.split('_').first) ?? 0;
  }

  /// Convert a stored local-download [Episode] back into a [PinepodsEpisode] so
  /// it can be rendered and played through the same widgets/path as every other
  /// (server) episode. The reverse of [localDownloadEpisode]'s conversion.
  static PinepodsEpisode toPinepodsEpisode(Episode episode) {
    return PinepodsEpisode(
      podcastName: episode.podcast ?? 'Unknown Podcast', // i18n-ignore
      episodeTitle: episode.title ?? '',
      episodePubDate: episode.publicationDate?.toIso8601String() ?? '',
      episodeDescription: episode.description ?? '',
      episodeArtwork: episode.imageUrl ?? '',
      // episodeUrl doubles as the now-playing match key; keep it as the original
      // content URL so highlighting lines up with the unified play path.
      episodeUrl: episode.contentUrl ?? '',
      episodeDuration: episode.duration, // stored in seconds
      // Episode.position is milliseconds; listenDuration is seconds.
      listenDuration: episode.position > 0 ? episode.position ~/ 1000 : null,
      episodeId: episodeIdFromGuid(episode.guid),
      completed: episode.played,
      saved: false,
      queued: false,
      downloaded: true,
      isYoutube: episode.pguid?.contains('youtube') ?? false,
      podcastId: null,
      localImagePath: episode.localImagePath,
    );
  }

  /// Clear the local download status cache (call on refresh)
  static void clearCache() {
    _localDownloadStatusCache.clear();
  }

  /// Check if episode is downloaded locally with caching
  static Future<bool> isEpisodeDownloadedLocally(
    BuildContext context, 
    PinepodsEpisode episode
  ) async {
    final guid = generateEpisodeGuid(episode);
    final logger = AppLogger();
    logger.debug('LocalDownload', 'Checking download status for episode: ${episode.episodeTitle}, GUID: $guid');
    
    // On its way counts too: it's what the user asked for, and it can be cancelled.
    if (PhoneDownloads.instance?.pendingIds.contains(episode.episodeId) ?? false) return true;

    // Check cache first
    if (_localDownloadStatusCache.containsKey(guid)) {
      logger.debug('LocalDownload', 'Found cached status for $guid: ${_localDownloadStatusCache[guid]}');
      return _localDownloadStatusCache[guid]!;
    }
    
    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      final repository = podcastBloc.podcastService.repository;

      // Matches both the current and the legacy timestamp-suffixed guid.
      final matchingEpisodes = await repository.findEpisodesByGuidOrLegacy(guid);

      logger.debug('LocalDownload', 'Repository lookup for $guid: found ${matchingEpisodes.length} matching episodes');

      final isDownloaded = await _resolvePresenceAndHeal(repository, matchingEpisodes, logger);

      logger.debug('LocalDownload', 'Final download status for $guid: $isDownloaded');

      // Cache the result
      _localDownloadStatusCache[guid] = isDownloaded;
      return isDownloaded;
    } catch (e) {
      final logger = AppLogger();
      logger.error('LocalDownload', 'Error checking local download status for episode: ${episode.episodeTitle}', e.toString());
      return false;
    }
  }

  /// Build the URL to download an episode's bytes from. When the user prefers
  /// server copies and the server already has this episode downloaded, this
  /// returns the server's stream endpoint so we mirror the server copy instead
  /// of re-fetching from the original feed. Returns null to fall back to the
  /// episode's original content URL.
  static String? resolveServerDownloadUrl(AppSettings settings, PinepodsEpisode episode) {
    // A video's sound only exists on the server.
    if (!episode.isYoutube && (!settings.preferServerDownloadSource || !episode.downloaded)) return null;
    if (episode.episodeId <= 0) return null;

    final server = settings.pinepodsServer;
    final apiKey = settings.pinepodsApiKey;
    final userId = settings.pinepodsUserId;
    if (server == null || server.isEmpty || apiKey == null || apiKey.isEmpty || userId == null) {
      return null;
    }

    final type = episode.isYoutube ? 'youtube' : 'episode';
    return '$server/api/data/stream/${episode.episodeId}'
        '?api_key=$apiKey&user_id=$userId&type=$type';
  }

  /// Checks each row in [matchingEpisodes] that's marked downloaded against
  /// the filesystem (not just the DB flag), heals - resets - any whose file
  /// is missing so the "Downloaded" badge stops lying about them, and
  /// returns whether at least one is genuinely present. See
  /// core/download_presence.dart for why matching can involve more than one
  /// row (legacy duplicate-guid downloads) and why the decision logic lives
  /// there as a plain, testable function rather than inline here.
  static Future<bool> _resolvePresenceAndHeal(
    Repository repository,
    List<Episode> matchingEpisodes,
    AppLogger logger,
  ) async {
    final downloadedRows = matchingEpisodes
        .where((ep) => ep.downloaded || ep.downloadState == DownloadState.downloaded)
        .toList();

    if (downloadedRows.isEmpty) return false;

    final fileExists = <Episode, bool>{};
    for (final row in downloadedRows) {
      fileExists[row] = await _fileActuallyExists(row);
    }

    final result = resolveDownloadPresence(matchingEpisodes, fileExists);

    for (final stale in result.staleRecords) {
      logger.warning('LocalDownload', 'Healing stale download record for missing file: ${stale.guid}');
      clearDownloadState(stale);
      await repository.saveEpisode(stale);
    }

    return result.isDownloaded;
  }

  static Future<bool> _fileActuallyExists(Episode episode) async {
    if (episode.filepath == null || episode.filename == null) return false;

    try {
      if (!await hasStoragePermission()) return false;

      final path = await resolvePath(episode);
      final file = File(path);
      return await file.exists() && (await file.length()) > 0;
    } catch (e) {
      return false;
    }
  }

  /// Update local download status cache
  static void updateLocalDownloadStatus(PinepodsEpisode episode, bool isDownloaded) {
    final guid = generateEpisodeGuid(episode);
    _localDownloadStatusCache[guid] = isDownloaded;
  }

  static void setLocalDownloadStatus(String guid, bool isDownloaded) => _localDownloadStatusCache[guid] = isDownloaded;

  /// Locally stored PinePods rows grouped by server episode id, so a list can
  /// be matched against the store in one read instead of one per episode.
  static Future<Map<int, List<Episode>>> localEpisodesById(Repository repository) async {
    final byId = <int, List<Episode>>{};
    for (final ep in await repository.findPinepodsEpisodes()) {
      final id = episodeIdFromGuid(ep.guid);
      if (id != 0) (byId[id] ??= []).add(ep);
    }
    return byId;
  }

  /// Proactively load local download status for a list of episodes
  static Future<void> loadLocalDownloadStatuses(
    BuildContext context, 
    List<PinepodsEpisode> episodes
  ) async {
    final logger = AppLogger();
    logger.debug('LocalDownload', 'Loading local download statuses for ${episodes.length} episodes');
    
    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      final repository = podcastBloc.podcastService.repository;

      final localById = await localEpisodesById(repository);

      for (final episode in episodes) {
        final guid = generateEpisodeGuid(episode);
        final matchingEpisodes = localById[episode.episodeId] ?? const <Episode>[];

        _localDownloadStatusCache[guid] = await _resolvePresenceAndHeal(repository, matchingEpisodes, logger);
        // Episode status checked
      }

      // Download statuses cached

    } catch (e) {
      logger.error('LocalDownload', 'Error loading local download statuses', e.toString());
    }
  }

  /// Queue an episode for the phone. Returns whether it is on its way or there already,
  /// or for an [automatic] download, whether this call is what put it in the queue.
  static Future<bool> localDownloadEpisode(BuildContext context, PinepodsEpisode episode, {bool automatic = false}) async {
    final logger = AppLogger();
    final queue = PhoneDownloads.instance;
    if (queue == null || episode.episodeId <= 0) return false;

    try {
      final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
      final repository = Provider.of<PodcastBloc>(context, listen: false).podcastService.repository;

      // Tapping download again once it's done must not start a second copy (#960);
      // the queue leaves out what it already has.
      final existing = await repository.findEpisodesByGuidOrLegacy(generateEpisodeGuid(episode));
      if (await _resolvePresenceAndHeal(repository, existing, logger)) {
        if (!automatic) await keepForUser([episode.episodeId]);
        return !automatic;
      }
      if (automatic && queue.contains(episode.episodeId)) return false;
      if (!automatic) await keepForUser([episode.episodeId]);

      final batch = await queue.add(
        [episode],
        // Someone who taps download wants it now, whatever the network.
        allowMobileData: !automatic || !settings.autoDownloadWifiOnly,
        automatic: automatic,
        first: !automatic,
      );
      return batch != null || (!automatic && queue.contains(episode.episodeId));
    } catch (e) {
      logger.error('LocalDownload', 'Error in local download for episode: ${episode.episodeTitle}', e.toString());
      return false;
    }
  }

  /// The user asked for these themselves, so the queue and mirror downloads, which delete
  /// what they fetched once it's no longer wanted there, let go of them.
  static Future<void> keepForUser(Iterable<int> episodeIds) async {
    final guids = {for (final id in episodeIds) 'pinepods_$id'};
    final prefs = await SharedPreferences.getInstance();
    for (final key in const [QueueDownloadService.managedGuidsKey, MirrorDownloadService.managedGuidsKey]) {
      final managed = prefs.getStringList(key);
      if (managed == null || !managed.any(guids.contains)) continue;
      await prefs.setStringList(key, managed.where((g) => !guids.contains(g)).toList());
    }
  }

  /// Ids of the episodes that are on this phone, checked against the files in one go.
  static Future<Set<int>> idsOnPhone(Repository repository) async {
    final ids = <int>{};
    for (final MapEntry(key: id, value: rows) in (await localEpisodesById(repository)).entries) {
      if (await _resolvePresenceAndHeal(repository, rows, AppLogger())) ids.add(id);
    }
    return ids;
  }

  /// Delete local download(s) for episode
  static Future<int> deleteLocalDownload(
    BuildContext context, 
    PinepodsEpisode episode
  ) async {
    final logger = AppLogger();
    
    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      final guid = generateEpisodeGuid(episode);
      final cancelled = await _cancelQueued(episode.episodeId);
      
      // Get all episodes and find matches with both new and old GUID formats
      final matchingEpisodes = await podcastBloc.podcastService.repository.findEpisodesByGuidOrLegacy(guid);
      
      logger.debug('LocalDownload', 'Found ${matchingEpisodes.length} episodes to delete for $guid');
      
      if (matchingEpisodes.isNotEmpty) {
        // Delete ALL matching episodes (handles duplicates from old timestamp GUIDs)
        for (final localEpisode in matchingEpisodes) {
          logger.debug('LocalDownload', 'Deleting episode: ${localEpisode.guid}');
          await _deleteFileAndRecord(podcastBloc, localEpisode);
        }
        
        // Update cache
        updateLocalDownloadStatus(episode, false);
        
        return matchingEpisodes.length;
      } else {
        return cancelled ? 1 : 0;
      }
    } catch (e) {
      logger.error('LocalDownload', 'Error deleting local download for episode: ${episode.episodeTitle}', e.toString());
      return 0;
    }
  }

  /// Delete local download(s) for a raw local-download [guid] (`pinepods_<id>`),
  /// including legacy `pinepods_<id>_<ts>` duplicates. Used by automatic
  /// download managers (queue/mirror) that only have the guid, not a full
  /// [PinepodsEpisode]. Returns the number of episode records deleted.
  static Future<int> deleteLocalDownloadByGuid(
    BuildContext context,
    String guid,
  ) async {
    final logger = AppLogger();

    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);

      await _cancelQueued(episodeIdFromGuid(guid), byUser: false);
      final matchingEpisodes = await podcastBloc.podcastService.repository.findEpisodesByGuidOrLegacy(guid);

      if (matchingEpisodes.isEmpty) {
        _localDownloadStatusCache[guid] = false;
        return 0;
      }

      for (final localEpisode in matchingEpisodes) {
        await _deleteFileAndRecord(podcastBloc, localEpisode);
      }
      _localDownloadStatusCache[guid] = false;
      return matchingEpisodes.length;
    } catch (e) {
      logger.error('LocalDownload', 'Error deleting local download for guid: $guid', e.toString());
      return 0;
    }
  }

  static Future<bool> _cancelQueued(int episodeId, {bool byUser = true}) async {
    final queue = PhoneDownloads.instance;
    if (queue == null || !queue.contains(episodeId)) return false;
    await queue.cancel(episodeId, byUser: byUser);
    return true;
  }

  /// Remove the downloaded file (cancelling an in-flight download), then the
  /// repository record.
  static Future<void> _deleteFileAndRecord(PodcastBloc podcastBloc, Episode episode) async {
    try {
      await podcastBloc.podcastService.deleteDownload(episode);
    } catch (e) {
      AppLogger().warning('LocalDownload', 'Could not remove file for ${episode.guid}: $e');
    }
    await podcastBloc.podcastService.repository.deleteEpisode(episode);
  }

  /// Show snackbar with message
  static void showSnackBar(BuildContext context, String message, Color backgroundColor) {
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(message),
        backgroundColor: backgroundColor,
        duration: const Duration(seconds: 2),
      ),
    );
  }
}