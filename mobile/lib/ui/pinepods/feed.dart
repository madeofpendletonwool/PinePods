// lib/ui/pinepods/feed.dart
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/ui/pinepods/hidden_episodes.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/logging/app_logger.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/ui/widgets/episode_context_menu.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_nav.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_episode_card.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_details.dart';
import 'package:pinepods_mobile/ui/utils/player_utils.dart';
import 'package:pinepods_mobile/ui/utils/local_download_utils.dart';
import 'package:pinepods_mobile/ui/utils/position_utils.dart';
import 'package:pinepods_mobile/ui/widgets/server_error_page.dart';
import 'package:pinepods_mobile/services/error_handling_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:sliver_tools/sliver_tools.dart';
import 'package:pinepods_mobile/l10n/L.dart';

class PinepodsFeed extends StatefulWidget {
  // Constructor with optional key parameter
  const PinepodsFeed({Key? key}) : super(key: key);

  @override
  State<PinepodsFeed> createState() => _PinepodsFeedState();
}

class _PinepodsFeedState extends State<PinepodsFeed> with HidesEpisodes {
  bool _isLoading = false;
  String _errorMessage = '';
  List<PinepodsEpisode> _episodes = [];
  final PinepodsService _pinepodsService = PinepodsService();
  // Use global audio service instead of creating local instance
  int? _contextMenuEpisodeIndex; // Index of episode showing context menu
  Map<String, bool> _localDownloadStatus = {}; // Cache for local download status

  // Pagination state
  int _offset = 0;
  int _total = 0;
  bool _isLoadingMore = false;

  // Favorites-only filter: when on, only show episodes whose podcast is a
  // favorite. Podcast-level favorite state comes from return_pods.
  bool _favoritesOnly = false;
  Set<int> _favoritePodcastIds = {};

  /// Original indices into [_episodes] that are currently visible given the
  /// favorites filter. Used so index-based handlers still address [_episodes].
  List<int> get _visibleIndices {
    if (!_favoritesOnly) {
      return List<int>.generate(_episodes.length, (i) => i);
    }
    final indices = <int>[];
    for (var i = 0; i < _episodes.length; i++) {
      final pid = _episodes[i].podcastId;
      if (pid != null && _favoritePodcastIds.contains(pid)) {
        indices.add(i);
      }
    }
    return indices;
  }

  @override
  void initState() {
    super.initState();
    _loadRecentEpisodes();
  }

  PinepodsAudioService? get _audioService {
    final service = GlobalServices.pinepodsAudioService;
    if (service == null) {
      final logger = AppLogger();
      logger.error(L.of(context)!.feed, 'Global audio service is null - this should not happen');
    }
    return service;
  }

  @override
  void onHiddenChanged(HiddenChange change) {
    if (!change.hidden) {
      _loadRecentEpisodes();
      return;
    }
    final before = _episodes.length;
    setState(() {
      _episodes.removeWhere(change.covers);
      final gone = before - _episodes.length;
      // The server doesn't count them any more either.
      _offset -= gone;
      _total -= gone;
    });
  }

  Future<void> _loadRecentEpisodes() async {
    setState(() {
      _isLoading = true;
      _errorMessage = '';
      _offset = 0;
      _total = 0;
      _episodes = [];
    });

    try {
      final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
      final settings = settingsBloc.currentSettings;

      if (settings.pinepodsServer == null ||
          settings.pinepodsApiKey == null ||
          settings.pinepodsUserId == null) {
        setState(() {
          _errorMessage = L.of(context)!.not_connected_please_login;
          _isLoading = false;
        });
        return;
      }

      // Set credentials in both local and global services
      _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
      GlobalServices.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

      // Use the stored user ID from login
      final userId = settings.pinepodsUserId!;

      final page = await _pinepodsService.getRecentEpisodes(userId, limit: 50, offset: 0);

      // Enrich episodes with best available positions (local vs server)
      final enrichedEpisodes = await PositionUtils.enrichEpisodesWithBestPositions(
        context,
        _pinepodsService,
        page.episodes,
        userId,
      );

      setState(() {
        _episodes = enrichedEpisodes;
        _total = page.total;
        _offset = enrichedEpisodes.length;
        _isLoading = false;
      });

      // After loading episodes, check their local download status
      await _loadLocalDownloadStatuses();
      await _loadFavoritePodcastIds(userId);
    } catch (e) {
      setState(() {
        _errorMessage = L.of(context)!.failed_to_load_recent_episodes_error(e.toString());
        _isLoading = false;
      });
    }
  }

  Future<void> _loadFavoritePodcastIds(int userId) async {
    try {
      final podcasts = await _pinepodsService.getUserPodcasts(userId);
      if (!mounted) return;
      setState(() {
        _favoritePodcastIds = podcasts
            .where((p) => p.isFavorite && p.id != null)
            .map((p) => p.id!)
            .toSet();
      });
    } catch (e) {
      // Non-fatal: favorites filter just won't have data.
    }
  }

  void _toggleFavoritesFilter() {
    setState(() => _favoritesOnly = !_favoritesOnly);
    if (_favoritesOnly) {
      final settings =
          Provider.of<SettingsBloc>(context, listen: false).currentSettings;
      final userId = settings.pinepodsUserId;
      if (userId != null) {
        _loadFavoritePodcastIds(userId);
      }
    }
  }

  Future<void> _loadMoreEpisodes() async {
    if (_isLoadingMore || _offset >= _total) return;

    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;

    if (settings.pinepodsServer == null ||
        settings.pinepodsApiKey == null ||
        settings.pinepodsUserId == null) {
      return;
    }

    final userId = settings.pinepodsUserId!;

    setState(() => _isLoadingMore = true);

    try {
      final page = await _pinepodsService.getRecentEpisodes(
        userId, limit: 50, offset: _offset,
      );

      final enrichedEpisodes = await PositionUtils.enrichEpisodesWithBestPositions(
        context,
        _pinepodsService,
        page.episodes,
        userId,
      );

      setState(() {
        _episodes.addAll(enrichedEpisodes);
        _total = page.total;
        _offset += enrichedEpisodes.length;
        _isLoadingMore = false;
      });

      await _loadLocalDownloadStatuses();
    } catch (e) {
      setState(() => _isLoadingMore = false);
    }
  }

  // Proactively load local download status for all episodes
  Future<void> _loadLocalDownloadStatuses() async {
    final logger = AppLogger();
    logger.debug(L.of(context)!.feed, 'Loading local download statuses for ${_episodes.length} episodes');
    
    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      
      final localById = await LocalDownloadUtils.localEpisodesById(
        podcastBloc.podcastService.repository,
      );

      for (final episode in _episodes) {
        final guid = _generateEpisodeGuid(episode);
        final matchingEpisodes = localById[episode.episodeId] ?? const <Episode>[];

        // Consider downloaded if ANY matching episode is downloaded
        final isDownloaded = matchingEpisodes.any((ep) =>
          ep.downloaded || ep.downloadState == DownloadState.downloaded
        );

        _localDownloadStatus[guid] = isDownloaded;
        // Episode status checked
      }
      
      // Download statuses cached
      
    } catch (e) {
      logger.error(L.current.feed, 'Error loading local download statuses', e.toString());
    }
  }

  Future<void> _refresh() async {
    // Clear local download status cache on refresh
    _localDownloadStatus.clear();
    await _loadRecentEpisodes();
  }

  Future<void> _playEpisode(PinepodsEpisode episode) async {
    final logger = AppLogger();
    logger.info(L.of(context)!.feed, 'Attempting to play episode: ${episode.episodeTitle}');
    
    if (_audioService == null) {
      logger.error(L.of(context)!.feed, 'Audio service not available for episode: ${episode.episodeTitle}');
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(L.of(context)!.audio_service_not_available),
          backgroundColor: Colors.red,
        ),
      );
      return;
    }

    try {
      // Start playing the episode with full PinePods integration
      await playPinepodsEpisodeWithOptionalFullScreen(
        context,
        _audioService!,
        episode,
        resume: episode.isStarted, // Resume if episode was previously started
      );

      logger.info(L.current.feed, 'Successfully started playing episode: ${episode.episodeTitle}');
    } catch (e) {
      logger.error(L.current.feed, 'Failed to play episode: ${episode.episodeTitle}', e.toString());
      
      // Show error message
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(L.current.failed_to_play_episode(e.toString())),
          backgroundColor: Colors.red,
          duration: const Duration(seconds: 3),
        ),
      );
    }
  }

  Future<void> _showContextMenu(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final isDownloadedLocally = await _isEpisodeDownloadedLocally(episode);

    if (!mounted) return;

    final pageContext = context;
    showDialog(
      context: context,
      barrierColor: Colors.black.withOpacity(0.3),
      builder: (context) => EpisodeContextMenu(
        episode: episode,
        isDownloadedLocally: isDownloadedLocally,
        onSave: () {
          Navigator.of(context).pop();
          _saveEpisode(episodeIndex);
        },
        onRemoveSaved: () {
          Navigator.of(context).pop();
          _removeSavedEpisode(episodeIndex);
        },
        onDownload: episode.downloaded 
          ? () {
              Navigator.of(context).pop();
              _deleteEpisode(episodeIndex);
            }
          : () {
              Navigator.of(context).pop();
              _downloadEpisode(episodeIndex);
            },
        onLocalDownload: () {
          Navigator.of(context).pop();
          _localDownloadEpisode(episodeIndex);
        },
        onDeleteLocalDownload: () {
          Navigator.of(context).pop();
          _deleteLocalDownload(episodeIndex);
        },
        onQueue: () {
          Navigator.of(context).pop();
          _toggleQueueEpisode(episodeIndex);
        },
        onQueueAt: (position) {
          Navigator.of(context).pop();
          _toggleQueueEpisode(episodeIndex, position: position);
        },
        onMarkComplete: () {
          Navigator.of(context).pop();
          _toggleMarkComplete(episodeIndex);
        },
        onDismiss: () {
          Navigator.of(context).pop();
        },
        onPodcastTap: () {
          Navigator.of(context).pop();
          navigateToPodcastById(
            pageContext,
            episode.podcastId,
            fallbackTitle: episode.podcastName,
            fallbackArtwork: episode.episodeArtwork,
          );
        },
      ),
    );
  }

  void _hideContextMenu() {
    setState(() {
      _contextMenuEpisodeIndex = null;
    });
  }

  Future<void> _saveEpisode(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    final userId = settings.pinepodsUserId;

    if (userId == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return;
    }

    // Set credentials if not already set
    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

    try {
      final success = await _pinepodsService.saveEpisode(
        episode.episodeId,
        userId,
        episode.isYoutube,
      );

      if (success) {
        // Update local state
        setState(() {
          _episodes[episodeIndex] = PinepodsEpisode(
            podcastName: episode.podcastName,
            episodeTitle: episode.episodeTitle,
            episodePubDate: episode.episodePubDate,
            episodeDescription: episode.episodeDescription,
            episodeArtwork: episode.episodeArtwork,
            episodeUrl: episode.episodeUrl,
            episodeDuration: episode.episodeDuration,
            listenDuration: episode.listenDuration,
            episodeId: episode.episodeId,
            completed: episode.completed,
            saved: true, // Mark as saved
            queued: episode.queued,
            downloaded: episode.downloaded,
            isYoutube: episode.isYoutube,
            isVideo: episode.isVideo,
          );
        });
        _showSnackBar(L.current.episode_saved, Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_save_episode, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_saving_episode(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _removeSavedEpisode(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    final userId = settings.pinepodsUserId;

    if (userId == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return;
    }

    // Set credentials if not already set
    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

    try {
      final success = await _pinepodsService.removeSavedEpisode(
        episode.episodeId,
        userId,
        episode.isYoutube,
      );

      if (success) {
        // Update local state
        setState(() {
          _episodes[episodeIndex] = PinepodsEpisode(
            podcastName: episode.podcastName,
            episodeTitle: episode.episodeTitle,
            episodePubDate: episode.episodePubDate,
            episodeDescription: episode.episodeDescription,
            episodeArtwork: episode.episodeArtwork,
            episodeUrl: episode.episodeUrl,
            episodeDuration: episode.episodeDuration,
            listenDuration: episode.listenDuration,
            episodeId: episode.episodeId,
            completed: episode.completed,
            saved: false, // Mark as not saved
            queued: episode.queued,
            downloaded: episode.downloaded,
            isYoutube: episode.isYoutube,
            isVideo: episode.isVideo,
          );
        });
        _showSnackBar(L.current.removed_from_saved_episodes, Colors.orange);
      } else {
        _showSnackBar(L.current.failed_to_remove_saved_episode, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_removing_saved_episode(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _downloadEpisode(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    final userId = settings.pinepodsUserId;

    if (userId == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return;
    }

    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

    try {
      final success = await _pinepodsService.downloadEpisode(
        episode.episodeId,
        userId,
        episode.isYoutube,
      );

      if (success) {
        setState(() {
          _episodes[episodeIndex] = _updateEpisodeProperty(episode, downloaded: true);
        });
        _showSnackBar(L.current.episode_download_queued, Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_queue_download, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_downloading_episode(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _deleteEpisode(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    final userId = settings.pinepodsUserId;

    if (userId == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return;
    }

    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

    try {
      final success = await _pinepodsService.deleteEpisode(
        episode.episodeId,
        userId,
        episode.isYoutube,
      );

      if (success) {
        setState(() {
          _episodes[episodeIndex] = _updateEpisodeProperty(episode, downloaded: false);
        });
        _showSnackBar(L.current.episode_deleted_from_server, Colors.orange);
      } else {
        _showSnackBar(L.current.failed_to_delete_episode, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_deleting_episode(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _toggleQueueEpisode(int episodeIndex, {String? position}) async {
    final episode = _episodes[episodeIndex];
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    final userId = settings.pinepodsUserId;

    if (userId == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return;
    }

    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

    try {
      bool success;
      if (episode.queued) {
        success = await _pinepodsService.removeQueuedEpisode(
          episode.episodeId,
          userId,
          episode.isYoutube,
        );
        if (success) {
          setState(() {
            _episodes[episodeIndex] = _updateEpisodeProperty(episode, queued: false);
          });
          _showSnackBar(L.current.removed_from_queue, Colors.orange);
        }
      } else {
        success = await _pinepodsService.queueEpisode(
          episode.episodeId,
          userId,
          episode.isYoutube,
          position: position,
        );
        if (success) {
          setState(() {
            _episodes[episodeIndex] = _updateEpisodeProperty(episode, queued: true);
          });
          _showSnackBar(L.current.added_to_queue_excl, Colors.green);
        }
      }

      if (!success) {
        _showSnackBar(L.current.failed_to_update_queue, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_updating_queue(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _toggleMarkComplete(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    final userId = settings.pinepodsUserId;

    if (userId == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return;
    }

    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);

    try {
      bool success;
      if (episode.completed) {
        success = await _pinepodsService.markEpisodeUncompleted(
          episode.episodeId,
          userId,
          episode.isYoutube,
        );
        if (success) {
          setState(() {
            _episodes[episodeIndex] = _updateEpisodeProperty(episode, completed: false);
          });
          _showSnackBar(L.current.marked_as_incomplete, Colors.orange);
        }
      } else {
        success = await _pinepodsService.markEpisodeCompleted(
          episode.episodeId,
          userId,
          episode.isYoutube,
        );
        if (success) {
          setState(() {
            _episodes[episodeIndex] = _updateEpisodeProperty(episode, completed: true);
          });
          _showSnackBar(L.current.marked_as_complete, Colors.green);
        }
      }

      if (!success) {
        _showSnackBar(L.current.failed_to_update_completion, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_updating_completion(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _localDownloadEpisode(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    
    try {
      // Convert PinepodsEpisode to Episode for local download
      final localEpisode = Episode(
        guid: _generateEpisodeGuid(episode),
        pguid: 'pinepods_${episode.podcastName.replaceAll(' ', '_').toLowerCase()}',
        podcast: episode.podcastName,
        title: episode.episodeTitle,
        description: episode.episodeDescription,
        imageUrl: episode.episodeArtwork,
        contentUrl: episode.episodeUrl,
        duration: episode.episodeDuration,
        publicationDate: DateTime.tryParse(episode.episodePubDate),
        author: episode.podcastName,
        season: 0,
        episode: 0,
        position: episode.listenDuration ?? 0,
        played: episode.completed,
        chapters: [],
        transcriptUrls: [],
      );
      final logger = AppLogger();
      logger.debug(L.of(context)!.feed, 'Created local episode with GUID: ${localEpisode.guid}');
      logger.debug(L.of(context)!.feed, 'Episode title: ${localEpisode.title}');
      logger.debug(L.of(context)!.feed, 'Episode URL: ${localEpisode.contentUrl}');
      
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      
      // First save the episode to the repository so it can be tracked
      await podcastBloc.podcastService.saveEpisode(localEpisode);
      logger.debug(L.current.feed, 'Episode saved to repository');
      
      // Use the download service from podcast bloc
      final success = await podcastBloc.downloadService.downloadEpisode(localEpisode);
      logger.debug(L.current.feed, 'Download service result: $success');
      
      if (success) {
        _updateLocalDownloadStatus(episode, true);
        _showSnackBar(L.current.episode_download_started, Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_start_download, Colors.red);
      }
    } catch (e) {
      final logger = AppLogger();
      logger.error(L.current.feed, 'Error in local download for episode: ${episode.episodeTitle}', e.toString());
      _showSnackBar(L.current.error_starting_local_download(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  Future<void> _deleteLocalDownload(int episodeIndex) async {
    final episode = _episodes[episodeIndex];
    final logger = AppLogger();
    
    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      final guid = _generateEpisodeGuid(episode);
      
      // Get all episodes and find matches with both new and old GUID formats
      final matchingEpisodes = await podcastBloc.podcastService.repository.findEpisodesByGuidOrLegacy(guid);
      
      logger.debug(L.current.feed, 'Found ${matchingEpisodes.length} episodes to delete for $guid');
      
      if (matchingEpisodes.isNotEmpty) {
        // Delete ALL matching episodes (handles duplicates from old timestamp GUIDs)
        for (final localEpisode in matchingEpisodes) {
          logger.debug(L.current.feed, 'Deleting episode: ${localEpisode.guid}');
          await podcastBloc.podcastService.repository.deleteEpisode(localEpisode);
        }
        
        // Update cache
        _updateLocalDownloadStatus(episode, false);
        
        final deletedCount = matchingEpisodes.length;
        _showSnackBar(L.current.deleted_local_downloads(deletedCount), Colors.orange);
      } else {
        _showSnackBar(L.current.local_download_not_found, Colors.red);
      }
    } catch (e) {
      logger.error(L.current.feed, 'Error deleting local download for episode: ${episode.episodeTitle}', e.toString());
      _showSnackBar(L.current.error_deleting_local_download(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  // Generate consistent GUID for PinePods episodes for local downloads
  String _generateEpisodeGuid(PinepodsEpisode episode) {
    return 'pinepods_${episode.episodeId}';
  }

  // Check if episode is downloaded locally
  Future<bool> _isEpisodeDownloadedLocally(PinepodsEpisode episode) async {
    final guid = _generateEpisodeGuid(episode);
    final logger = AppLogger();
    logger.debug(L.of(context)!.feed, 'Checking download status for episode: ${episode.episodeTitle}, GUID: $guid');
    
    // Check cache first
    if (_localDownloadStatus.containsKey(guid)) {
      logger.debug(L.of(context)!.feed, 'Found cached status for $guid: ${_localDownloadStatus[guid]}');
      return _localDownloadStatus[guid]!;
    }
    
    try {
      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      
      // Get all episodes and find matches with both new and old GUID formats
      final matchingEpisodes = await podcastBloc.podcastService.repository.findEpisodesByGuidOrLegacy(guid);
      
      logger.debug(L.current.feed, 'Repository lookup for $guid: found ${matchingEpisodes.length} matching episodes');
      
      // Found matching episodes
      
      // Consider downloaded if ANY matching episode is downloaded
      final isDownloaded = matchingEpisodes.any((ep) => 
        ep.downloaded || ep.downloadState == DownloadState.downloaded
      );
      
      logger.debug(L.current.feed, 'Final download status for $guid: $isDownloaded');
      
      // Cache the result
      _localDownloadStatus[guid] = isDownloaded;
      return isDownloaded;
    } catch (e) {
      final logger = AppLogger();
      logger.error(L.current.feed, 'Error checking local download status for episode: ${episode.episodeTitle}', e.toString());
      return false;
    }
  }

  // Update local download status cache
  void _updateLocalDownloadStatus(PinepodsEpisode episode, bool isDownloaded) {
    final guid = _generateEpisodeGuid(episode);
    _localDownloadStatus[guid] = isDownloaded;
  }

  // Helper method to update episode properties efficiently
  PinepodsEpisode _updateEpisodeProperty(
    PinepodsEpisode episode, {
    bool? saved,
    bool? downloaded,
    bool? queued,
    bool? completed,
  }) {
    return PinepodsEpisode(
      podcastName: episode.podcastName,
      episodeTitle: episode.episodeTitle,
      episodePubDate: episode.episodePubDate,
      episodeDescription: episode.episodeDescription,
      episodeArtwork: episode.episodeArtwork,
      episodeUrl: episode.episodeUrl,
      episodeDuration: episode.episodeDuration,
      listenDuration: episode.listenDuration,
      episodeId: episode.episodeId,
      completed: completed ?? episode.completed,
      saved: saved ?? episode.saved,
      queued: queued ?? episode.queued,
      downloaded: downloaded ?? episode.downloaded,
      isYoutube: episode.isYoutube,
      isVideo: episode.isVideo,
    );
  }

  void _showSnackBar(String message, Color backgroundColor) {
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(message),
        backgroundColor: backgroundColor,
        duration: const Duration(seconds: 2),
      ),
    );
  }

  @override
  void dispose() {
    // Don't dispose global audio service - it should persist across pages
    super.dispose();
  }


  @override
  Widget build(BuildContext context) {
    if (_isLoading) {
      return const SliverFillRemaining(
        hasScrollBody: false,
        child: Center(child: CircularProgressIndicator()),
      );
    }

    if (_errorMessage.isNotEmpty) {
      return SliverServerErrorPage(
        errorMessage: _errorMessage.isServerConnectionError 
          ? null 
          : _errorMessage,
        onRetry: _refresh,
        title: L.of(context)!.feed_unavailable,
        subtitle: _errorMessage.isServerConnectionError
          ? L.of(context)!.unable_to_connect_server
          : L.of(context)!.failed_to_load_recent_episodes,
      );
    }

    if (_episodes.isEmpty) {
      return SliverFillRemaining(
        hasScrollBody: false,
        child: Center(
          child: SoftEmptyState(
            icon: PhosphorIconsRegular.tray,
            title: L.of(context)!.no_recent_episodes,
            body: L.of(context)!.feed_empty_body,
          ),
        ),
      );
    }

    return MultiSliver(
      children: [
        SliverToBoxAdapter(
          child: SoftSectionHeader(
            title: L.of(context)!.feed,
            trailing: [
              IconButton(
                tooltip: L.of(context)!.refresh,
                icon: const Icon(PhosphorIconsRegular.arrowClockwise),
                onPressed: _refresh,
              ),
            ],
          ),
        ),
        ListToolbar.sliver(
          context,
          ListToolbar<void>(
            filters: [
              ToolbarFilter(
                label: L.of(context)!.filter_all,
                selected: !_favoritesOnly,
                onTap: () {
                  if (_favoritesOnly) _toggleFavoritesFilter();
                },
              ),
              ToolbarFilter(
                label: L.of(context)!.favorites,
                icon: _favoritesOnly ? PhosphorIconsFill.star : PhosphorIconsRegular.star,
                selected: _favoritesOnly,
                onTap: _toggleFavoritesFilter,
              ),
            ],
          ),
        ),
        _buildEpisodesList(),
      ],
    );
  }

  Widget _buildEpisodesList() {
    final showFooter = _isLoadingMore || _offset < _total;
    final visibleIndices = _visibleIndices;
    final showEmptyFavorites =
        _favoritesOnly && visibleIndices.isEmpty && !showFooter;
    return SliverList(
      delegate: SliverChildBuilderDelegate(
        (context, index) {
          if (showEmptyFavorites && index == 0) {
            return SoftEmptyState(
              icon: PhosphorIconsRegular.star,
              title: L.of(context)!.no_favorite_episodes,
              body: L.of(context)!.favorites_empty_body,
            );
          }

          final position = index;

          // Footer: loading spinner that triggers the next page when rendered
          if (showFooter && position == visibleIndices.length) {
            if (!_isLoadingMore) {
              WidgetsBinding.instance.addPostFrameCallback((_) => _loadMoreEpisodes());
            }
            return const Padding(
              padding: EdgeInsets.symmetric(vertical: 16.0),
              child: Center(child: CircularProgressIndicator()),
            );
          }

          final episodeIndex = visibleIndices[position];

          return PinepodsEpisodeCard(
            episode: _episodes[episodeIndex],
            onTap: () {
              Navigator.push(
                context,
                MaterialPageRoute(
                  builder: (context) => PinepodsEpisodeDetails(
                    initialEpisode: _episodes[episodeIndex],
                  ),
                ),
              );
            },
            onLongPress: () => _showContextMenu(episodeIndex),
            onPlayPressed: () => _playEpisode(_episodes[episodeIndex]),
          );
        },
        // Visible episodes, + optional footer or empty message
        childCount: (showEmptyFavorites ? 1 : visibleIndices.length) +
            (showFooter ? 1 : 0),
      ),
    );
  }
}
