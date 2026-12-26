// lib/ui/pinepods/downloads.dart
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/download_activity.dart';
import 'package:pinepods_mobile/ui/pinepods/action_queue.dart';
import 'package:pinepods_mobile/bloc/podcast/episode_bloc.dart';
import 'package:pinepods_mobile/state/bloc_state.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_episode_card.dart';
import 'package:pinepods_mobile/ui/widgets/episode_context_menu.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_nav.dart';
import 'package:pinepods_mobile/ui/widgets/platform_progress_indicator.dart';
import 'package:pinepods_mobile/services/error_handling_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/network/connectivity_service.dart';
import 'package:pinepods_mobile/ui/utils/local_download_utils.dart';
import 'package:pinepods_mobile/ui/utils/player_utils.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_details.dart';
import 'package:provider/provider.dart';
import 'package:logging/logging.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:sliver_tools/sliver_tools.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/utils/thumbnail.dart';

/// Sort direction options for downloads
enum DownloadSortDirection {
  newestFirst,
  oldestFirst,
  titleAZ,
  titleZA,
}

/// Download type filter options
enum DownloadTypeFilter {
  all,
  serverOnly,
  localOnly,
}

/// Per-podcast lazy-load state for server downloads
class _PodcastPageState {
  List<PinepodsEpisode> episodes;
  int offset;
  int total;
  bool loadingMore;

  _PodcastPageState({
    this.episodes = const [],
    this.offset = 0,
    this.total = 0,
    this.loadingMore = false,
  });
}

class PinepodsDownloads extends StatefulWidget {
  const PinepodsDownloads({super.key});

  @override
  State<PinepodsDownloads> createState() => _PinepodsDownloadsState();
}

class _PinepodsDownloadsState extends State<PinepodsDownloads> {
  static const int _pageSize = 50;

  final log = Logger('PinepodsDownloads');
  final PinepodsService _pinepodsService = PinepodsService();

  // Server side: podcast summaries + per-podcast lazy state
  List<PodcastDownloadSummary> _serverPodcastSummaries = [];
  final Map<int, _PodcastPageState> _podcastPageState = {};

  // Local downloads (unchanged)
  List<Episode> _localDownloads = [];
  Map<String, List<Episode>> _localDownloadsByPodcast = {};

  bool _isLoadingServerSummary = false;
  bool _isLoadingLocalDownloads = false;
  String? _errorMessage;

  Set<String> _expandedPodcasts = {};
  int? _contextMenuEpisodeIndex;
  bool _isServerEpisode = false;

  // Search functionality
  final TextEditingController _searchController = TextEditingController();
  String _searchQuery = '';
  Map<String, List<Episode>> _filteredLocalDownloadsByPodcast = {};

  // Sort and filter state
  DownloadSortDirection _sortDirection = DownloadSortDirection.newestFirst;
  DownloadTypeFilter _typeFilter = DownloadTypeFilter.all;
  static const String _sortPreferenceKey = 'downloads_sort_direction';

  @override
  void initState() {
    super.initState();
    _loadSortPreference();
    _loadDownloads();
    _searchController.addListener(_onSearchChanged);
    ConnectivityService.instance.addListener(_onConnectivityChanged);
  }

  /// Fetch the server's downloads once it can be reached again.
  void _onConnectivityChanged() {
    if (!mounted || ConnectivityService.instance.isOffline) return;
    if (_errorMessage != null && !_isLoadingServerSummary) _loadServerDownloadSummary();
  }

  Future<void> _loadSortPreference() async {
    final prefs = await SharedPreferences.getInstance();
    final savedSort = prefs.getString(_sortPreferenceKey);
    if (savedSort != null) {
      setState(() {
        _sortDirection = _sortDirectionFromString(savedSort);
      });
    }
  }

  Future<void> _saveSortPreference(DownloadSortDirection direction) async {
    final prefs = await SharedPreferences.getInstance();
    await prefs.setString(_sortPreferenceKey, _sortDirectionToString(direction));
  }

  String _sortDirectionToString(DownloadSortDirection direction) {
    switch (direction) {
      case DownloadSortDirection.newestFirst:
        return 'newest';
      case DownloadSortDirection.oldestFirst:
        return 'oldest';
      case DownloadSortDirection.titleAZ:
        return 'title_az';
      case DownloadSortDirection.titleZA:
        return 'title_za';
    }
  }

  DownloadSortDirection _sortDirectionFromString(String value) {
    switch (value) {
      case 'oldest':
        return DownloadSortDirection.oldestFirst;
      case 'title_az':
        return DownloadSortDirection.titleAZ;
      case 'title_za':
        return DownloadSortDirection.titleZA;
      case 'newest':
      default:
        return DownloadSortDirection.newestFirst;
    }
  }

  void _setSortDirection(DownloadSortDirection direction) {
    setState(() {
      _sortDirection = direction;
      _filterLocalDownloads();
    });
    _saveSortPreference(direction);
  }

  void _setTypeFilter(DownloadTypeFilter filter) {
    setState(() {
      _typeFilter = filter;
    });
  }

  void _clearAllFilters() {
    setState(() {
      _typeFilter = DownloadTypeFilter.all;
      _searchController.clear();
      _searchQuery = '';
      _filterLocalDownloads();
    });
  }

  @override
  void dispose() {
    ConnectivityService.instance.removeListener(_onConnectivityChanged);
    _searchController.dispose();
    super.dispose();
  }

  void _onSearchChanged() {
    setState(() {
      _searchQuery = _searchController.text;
      _filterLocalDownloads();
    });
  }

  void _filterLocalDownloads([Map<String, List<Episode>>? localDownloadsByPodcast]) {
    final downloadsToFilter = localDownloadsByPodcast ?? _localDownloadsByPodcast;
    _filteredLocalDownloadsByPodcast = {};

    for (final entry in downloadsToFilter.entries) {
      final podcastName = entry.key;
      final episodes = entry.value;

      List<Episode> filtered;
      if (_searchQuery.isEmpty) {
        filtered = List.from(episodes);
      } else {
        filtered = episodes.where((episode) {
          return (episode.title ?? '').toLowerCase().contains(_searchQuery.toLowerCase()) ||
                 (episode.podcast ?? '').toLowerCase().contains(_searchQuery.toLowerCase());
        }).toList();
      }

      filtered.sort((a, b) {
        switch (_sortDirection) {
          case DownloadSortDirection.newestFirst:
            return _compareLocalDates(b.publicationDate, a.publicationDate);
          case DownloadSortDirection.oldestFirst:
            return _compareLocalDates(a.publicationDate, b.publicationDate);
          case DownloadSortDirection.titleAZ:
            return (a.title ?? '').toLowerCase().compareTo((b.title ?? '').toLowerCase());
          case DownloadSortDirection.titleZA:
            return (b.title ?? '').toLowerCase().compareTo((a.title ?? '').toLowerCase());
        }
      });

      if (filtered.isNotEmpty) {
        _filteredLocalDownloadsByPodcast[podcastName] = filtered;
      }
    }
  }

  int _compareLocalDates(DateTime? dateA, DateTime? dateB) {
    final a = dateA ?? DateTime(1970);
    final b = dateB ?? DateTime(1970);
    return a.compareTo(b);
  }

  Future<void> _loadDownloads() async {
    await Future.wait([
      _loadServerDownloadSummary(),
      _loadLocalDownloads(),
    ]);
  }

  Future<void> _loadServerDownloadSummary() async {
    setState(() {
      _isLoadingServerSummary = true;
      _errorMessage = null;
    });

    try {
      final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
      final settings = settingsBloc.currentSettings;

      if (settings.pinepodsServer != null &&
          settings.pinepodsApiKey != null &&
          settings.pinepodsUserId != null) {
        _pinepodsService.setCredentials(
          settings.pinepodsServer!,
          settings.pinepodsApiKey!,
        );

        final summaries = await _pinepodsService.getPodcastDownloadSummary(settings.pinepodsUserId!);

        setState(() {
          _serverPodcastSummaries = summaries;
          _isLoadingServerSummary = false;
        });
      } else {
        setState(() {
          _isLoadingServerSummary = false;
        });
      }
    } catch (e) {
      log.severe('Error loading server download summary: $e');
      if (!mounted) return;
      setState(() {
        _errorMessage = L.of(context)!.failed_to_load_server_downloads(e.toString());
        _isLoadingServerSummary = false;
      });
    }
  }

  Future<void> _loadEpisodesForPodcast(int podcastId) async {
    final current = _podcastPageState[podcastId];
    if (current != null && (current.loadingMore || current.offset >= current.total && current.total > 0)) {
      return;
    }

    final isFirstLoad = current == null;
    final offset = current?.offset ?? 0;

    setState(() {
      _podcastPageState[podcastId] = _PodcastPageState(
        episodes: current?.episodes ?? [],
        offset: offset,
        total: current?.total ?? 0,
        loadingMore: true,
      );
    });

    try {
      final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
      final settings = settingsBloc.currentSettings;

      if (settings.pinepodsUserId != null) {
        final page = await _pinepodsService.getPodcastDownloadsPaged(
          settings.pinepodsUserId!,
          podcastId,
          limit: _pageSize,
          offset: offset,
        );

        setState(() {
          final existingEpisodes = isFirstLoad ? <PinepodsEpisode>[] : (current?.episodes ?? []);
          final allEpisodes = [...existingEpisodes, ...page.episodes];
          _podcastPageState[podcastId] = _PodcastPageState(
            episodes: allEpisodes,
            offset: allEpisodes.length,
            total: page.total,
            loadingMore: false,
          );
        });
      }
    } catch (e) {
      log.severe('Error loading episodes for podcast $podcastId: $e');
      setState(() {
        _podcastPageState[podcastId] = _PodcastPageState(
          episodes: current?.episodes ?? [],
          offset: current?.offset ?? 0,
          total: current?.total ?? 0,
          loadingMore: false,
        );
      });
    }
  }

  Future<void> _loadLocalDownloads() async {
    setState(() {
      _isLoadingLocalDownloads = true;
    });

    try {
      final episodeBloc = Provider.of<EpisodeBloc>(context, listen: false);
      episodeBloc.fetchDownloads(false);

      final podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      final directDownloads = await podcastBloc.podcastService.loadDownloads();
      print('DEBUG: Direct downloads from repository: ${directDownloads.length} episodes');
      for (var episode in directDownloads) {
        print('DEBUG: Episode: ${episode.title}, GUID: ${episode.guid}, Downloaded: ${episode.downloaded}, Percentage: ${episode.downloadPercentage}');
      }

      setState(() {
        _isLoadingLocalDownloads = false;
      });
    } catch (e) {
      log.severe('Error loading local downloads: $e');
      setState(() {
        _isLoadingLocalDownloads = false;
      });
    }
  }

  Map<String, List<Episode>> _groupLocalEpisodesByPodcast(List<Episode> episodes) {
    final grouped = <String, List<Episode>>{};

    for (final episode in episodes) {
      final podcastName = episode.podcast ?? L.of(context)!.unknown_podcast;
      if (!grouped.containsKey(podcastName)) {
        grouped[podcastName] = [];
      }
      grouped[podcastName]!.add(episode);
    }

    for (final episodes in grouped.values) {
      episodes.sort((a, b) {
        if (a.publicationDate == null || b.publicationDate == null) {
          return 0;
        }
        return b.publicationDate!.compareTo(a.publicationDate!);
      });
    }

    return grouped;
  }

  void _togglePodcastExpansion(String podcastKey, {int? podcastId}) {
    final wasExpanded = _expandedPodcasts.contains(podcastKey);
    setState(() {
      if (wasExpanded) {
        _expandedPodcasts.remove(podcastKey);
      } else {
        _expandedPodcasts.add(podcastKey);
      }
    });

    // Lazy-load first page when expanding a server podcast for the first time
    if (!wasExpanded && podcastId != null && !_podcastPageState.containsKey(podcastId)) {
      _loadEpisodesForPodcast(podcastId);
    }
  }

  Future<void> _handleServerEpisodeDelete(PinepodsEpisode episode, int podcastId) async {
    try {
      final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
      final settings = settingsBloc.currentSettings;

      if (settings.pinepodsUserId != null) {
        final success = await _pinepodsService.deleteEpisode(
          episode.episodeId,
          settings.pinepodsUserId!,
          episode.isYoutube,
        );

        if (success) {
          setState(() {
            final podState = _podcastPageState[podcastId];
            if (podState != null) {
              podState.episodes.removeWhere((e) => e.episodeId == episode.episodeId);
              podState.offset = podState.episodes.length;
              if (podState.total > 0) podState.total--;
            }
            // Remove summary if no more episodes
            _serverPodcastSummaries = _serverPodcastSummaries.map((s) {
              if (s.podcastId == podcastId) {
                return PodcastDownloadSummary(
                  podcastId: s.podcastId,
                  podcastName: s.podcastName,
                  artworkUrl: s.artworkUrl,
                  episodeCount: (s.episodeCount - 1).clamp(0, s.episodeCount),
                );
              }
              return s;
            }).where((s) => s.episodeCount > 0 || (_podcastPageState[s.podcastId]?.episodes.isNotEmpty ?? false)).toList();
          });
        } else {
          _showErrorSnackBar(L.current.failed_to_delete_from_server);
        }
      }
    } catch (e) {
      log.severe('Error deleting server episode: $e');
      _showErrorSnackBar(L.current.error_deleting_episode(e.toString()));
    }
  }

  void _handleLocalEpisodeDelete(Episode episode) {
    final episodeBloc = Provider.of<EpisodeBloc>(context, listen: false);
    episodeBloc.deleteDownload(episode);
  }

  void _showContextMenu(int episodeIndex, bool isServerEpisode) {
    setState(() {
      _contextMenuEpisodeIndex = episodeIndex;
      _isServerEpisode = isServerEpisode;
    });
  }

  void _hideContextMenu() {
    setState(() {
      _contextMenuEpisodeIndex = null;
      _isServerEpisode = false;
    });
  }

  Future<void> _localDownloadServerEpisode(PinepodsEpisode episode) async {
    try {
      final success = await LocalDownloadUtils.localDownloadEpisode(context, episode);

      if (success) {
        _showSnackBar(L.current.episode_download_started, Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_start_download, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_starting_local_download(e.toString()), Colors.red);
    }

    _hideContextMenu();
  }

  /// Rebuild a [PinepodsEpisode] with one or more status flags changed
  /// (preserves podcastId, unlike some other pages' equivalents).
  PinepodsEpisode _updateEpisodeFlags(
    PinepodsEpisode e, {
    bool? saved,
    bool? queued,
    bool? completed,
    bool? downloaded,
  }) {
    return PinepodsEpisode(
      podcastName: e.podcastName,
      episodeTitle: e.episodeTitle,
      episodePubDate: e.episodePubDate,
      episodeDescription: e.episodeDescription,
      episodeArtwork: e.episodeArtwork,
      episodeUrl: e.episodeUrl,
      episodeDuration: e.episodeDuration,
      listenDuration: e.listenDuration,
      episodeId: e.episodeId,
      completed: completed ?? e.completed,
      saved: saved ?? e.saved,
      queued: queued ?? e.queued,
      downloaded: downloaded ?? e.downloaded,
      isYoutube: e.isYoutube,
      isVideo: e.isVideo,
      podcastId: e.podcastId,
    );
  }

  /// Ensure credentials are set and return the current userId, or null (after
  /// showing a snackbar) when not logged in.
  int? _requireUserId() {
    final settings =
        Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    final userId = settings.pinepodsUserId;
    if (userId == null ||
        settings.pinepodsServer == null ||
        settings.pinepodsApiKey == null) {
      _showSnackBar(L.of(context)!.not_logged_in, Colors.red);
      return null;
    }
    _pinepodsService.setCredentials(
        settings.pinepodsServer!, settings.pinepodsApiKey!);
    return userId;
  }

  /// Replace a server episode in per-podcast page state so its status icons
  /// update in place after an action.
  void _updateServerEpisodeInState(int podcastId, PinepodsEpisode updated) {
    setState(() {
      final st = _podcastPageState[podcastId];
      if (st == null) return;
      final i =
          st.episodes.indexWhere((e) => e.episodeId == updated.episodeId);
      if (i != -1) st.episodes[i] = updated;
    });
  }

  Future<void> _toggleSaveEpisode(
    PinepodsEpisode episode,
    void Function(PinepodsEpisode) onUpdated,
  ) async {
    final userId = _requireUserId();
    if (userId == null) return;
    try {
      final wasSaved = episode.saved;
      final success = wasSaved
          ? await _pinepodsService.removeSavedEpisode(
              episode.episodeId, userId, episode.isYoutube)
          : await _pinepodsService.saveEpisode(
              episode.episodeId, userId, episode.isYoutube);
      if (success) {
        onUpdated(_updateEpisodeFlags(episode, saved: !wasSaved));
        _showSnackBar(wasSaved ? 'Removed from saved' : L.current.episode_saved,
            wasSaved ? Colors.orange : Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_update_saved_status, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_updating_saved_status(e.toString()), Colors.red);
    }
  }

  Future<void> _toggleQueueEpisode(
    PinepodsEpisode episode,
    void Function(PinepodsEpisode) onUpdated, {
    String? position,
  }) async {
    final userId = _requireUserId();
    if (userId == null) return;
    try {
      final wasQueued = episode.queued;
      final success = wasQueued
          ? await _pinepodsService.removeQueuedEpisode(
              episode.episodeId, userId, episode.isYoutube)
          : await _pinepodsService.queueEpisode(
              episode.episodeId, userId, episode.isYoutube, position: position);
      if (success) {
        onUpdated(_updateEpisodeFlags(episode, queued: !wasQueued));
        _showSnackBar(wasQueued ? 'Removed from queue' : L.current.added_to_queue_excl,
            wasQueued ? Colors.orange : Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_update_queue, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_updating_queue(e.toString()), Colors.red);
    }
  }

  Future<void> _toggleMarkComplete(
    PinepodsEpisode episode,
    void Function(PinepodsEpisode) onUpdated,
  ) async {
    final userId = _requireUserId();
    if (userId == null) return;
    try {
      final wasCompleted = episode.completed;
      final success = wasCompleted
          ? await _pinepodsService.markEpisodeUncompleted(
              episode.episodeId, userId, episode.isYoutube)
          : await _pinepodsService.markEpisodeCompleted(
              episode.episodeId, userId, episode.isYoutube);
      if (success) {
        onUpdated(_updateEpisodeFlags(episode, completed: !wasCompleted));
        _showSnackBar(
            wasCompleted ? 'Marked as incomplete' : L.current.marked_as_complete,
            wasCompleted ? Colors.orange : Colors.green);
      } else {
        _showSnackBar(L.current.failed_to_update_completion_short, Colors.red);
      }
    } catch (e) {
      _showSnackBar(L.current.error_updating_completion(e.toString()), Colors.red);
    }
  }

  void _showErrorSnackBar(String message) {
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(message), backgroundColor: Colors.red),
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

  Widget _buildServerPodcastDropdown(PodcastDownloadSummary summary) {
    final podcastKey = 'server_${summary.podcastId}';
    final isExpanded = _expandedPodcasts.contains(podcastKey);
    final pageState = _podcastPageState[summary.podcastId];
    final episodes = pageState?.episodes ?? [];
    final total = pageState?.total ?? summary.episodeCount;
    final offset = pageState?.offset ?? 0;
    final loadingMore = pageState?.loadingMore ?? false;
    final hasMore = offset < total;

    // Filter loaded episodes by search query
    final filtered = _searchQuery.isEmpty
        ? episodes
        : episodes.where((e) =>
            e.episodeTitle.toLowerCase().contains(_searchQuery.toLowerCase()) ||
            e.podcastName.toLowerCase().contains(_searchQuery.toLowerCase())).toList();

    return Card(
      margin: const EdgeInsets.symmetric(horizontal: 12.0, vertical: 4.0),
      child: Column(
        children: [
          ListTile(
            leading: summary.artworkUrl != null
                ? ClipRRect(
                    borderRadius: BorderRadius.circular(4),
                    child: Image.network(
                      serverImageUrl(summary.artworkUrl!),
                      width: 40,
                      height: 40,
                      fit: BoxFit.cover,
                      errorBuilder: (_, __, ___) => const Icon(PhosphorIconsFill.cloudArrowDown, color: Colors.blue),
                    ),
                  )
                : const Icon(PhosphorIconsFill.cloudArrowDown, color: Colors.blue),
            title: Text(
              summary.podcastName,
              style: const TextStyle(fontWeight: FontWeight.bold),
            ),
            subtitle: Text(L.of(context)!.episodes_count(total)),
            trailing: Icon(isExpanded ? PhosphorIconsRegular.caretUp : PhosphorIconsRegular.caretDown),
            onTap: () => _togglePodcastExpansion(podcastKey, podcastId: summary.podcastId),
          ),
          if (isExpanded) ...[
            if (loadingMore && episodes.isEmpty)
              const Padding(
                padding: EdgeInsets.all(16),
                child: Center(child: PlatformProgressIndicator()),
              )
            else ...[
              ...filtered.map((episode) => _buildServerEpisodeTile(episode, summary.podcastId)),
              if (loadingMore)
                const Padding(
                  padding: EdgeInsets.all(8),
                  child: Center(child: PlatformProgressIndicator()),
                )
              else if (hasMore)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 8),
                  child: TextButton.icon(
                    onPressed: () => _loadEpisodesForPodcast(summary.podcastId),
                    icon: const Icon(PhosphorIconsRegular.caretDown),
                    label: Text(L.of(context)!.load_more_remaining(total - offset)),
                  ),
                ),
            ],
          ],
        ],
      ),
    );
  }

  /// Render a server download using the standard episode card so it looks and
  /// behaves identically to episodes elsewhere in the app (artwork, podcast
  /// name, date/duration, progress, status icons). Stays nested inside the
  /// per-podcast dropdown; the context menu moves to long-press like other cards.
  Widget _buildServerEpisodeTile(PinepodsEpisode episode, int podcastId) {
    return PinepodsEpisodeCard(
      episode: episode,
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute(
          builder: (context) => PinepodsEpisodeDetails(initialEpisode: episode),
        ),
      ),
      onPlayPressed: () => _playServerEpisode(episode),
      onLongPress: () => _showServerContextMenu(episode, podcastId),
    );
  }

  void _showServerContextMenu(PinepodsEpisode episode, int podcastId) {
    final pageContext = context;
    showDialog(
      context: context,
      barrierColor: Colors.black.withOpacity(0.3),
      builder: (context) => EpisodeContextMenu(
        episode: episode,
        onSave: () {
          Navigator.of(context).pop();
          _toggleSaveEpisode(
              episode, (u) => _updateServerEpisodeInState(podcastId, u));
        },
        onRemoveSaved: () {
          Navigator.of(context).pop();
          _toggleSaveEpisode(
              episode, (u) => _updateServerEpisodeInState(podcastId, u));
        },
        onQueue: () {
          Navigator.of(context).pop();
          _toggleQueueEpisode(
              episode, (u) => _updateServerEpisodeInState(podcastId, u));
        },
        onQueueAt: (position) {
          Navigator.of(context).pop();
          _toggleQueueEpisode(
              episode, (u) => _updateServerEpisodeInState(podcastId, u), position: position);
        },
        onMarkComplete: () {
          Navigator.of(context).pop();
          _toggleMarkComplete(
              episode, (u) => _updateServerEpisodeInState(podcastId, u));
        },
        onDownload: () {
          Navigator.of(context).pop();
          _handleServerEpisodeDelete(episode, podcastId);
        },
        onLocalDownload: () {
          Navigator.of(context).pop();
          _localDownloadServerEpisode(episode);
        },
        onDismiss: () => Navigator.of(context).pop(),
        onPodcastTap: () {
          Navigator.of(context).pop();
          navigateToPodcastById(
            pageContext,
            podcastId,
            fallbackTitle: episode.podcastName,
            fallbackArtwork: episode.episodeArtwork,
          );
        },
      ),
    );
  }

  /// Flatten the per-podcast local download map into a single list sorted by the
  /// active sort control. Local downloads render as a flat list of standard
  /// episode cards (no per-podcast dropdown) so they match the rest of the app.
  List<Episode> _flattenLocalDownloads(Map<String, List<Episode>> byPodcast) {
    final all = <Episode>[];
    for (final list in byPodcast.values) {
      all.addAll(list);
    }
    all.sort((a, b) {
      switch (_sortDirection) {
        case DownloadSortDirection.newestFirst:
          return _compareLocalDates(b.publicationDate, a.publicationDate);
        case DownloadSortDirection.oldestFirst:
          return _compareLocalDates(a.publicationDate, b.publicationDate);
        case DownloadSortDirection.titleAZ:
          return (a.title ?? '').toLowerCase().compareTo((b.title ?? '').toLowerCase());
        case DownloadSortDirection.titleZA:
          return (b.title ?? '').toLowerCase().compareTo((a.title ?? '').toLowerCase());
      }
    });
    return all;
  }

  /// Render a single local download using the standard episode card so it looks
  /// and behaves identically to server episodes (tap opens the episode page,
  /// long-press shows the context menu, play uses the unified path).
  Widget _buildLocalEpisodeCard(Episode episode) {
    final pe = LocalDownloadUtils.toPinepodsEpisode(episode);
    return PinepodsEpisodeCard(
      episode: pe,
      isLocalDownload: true,
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute(
          builder: (context) => PinepodsEpisodeDetails(initialEpisode: pe),
        ),
      ),
      onPlayPressed: () => _playLocalEpisode(episode),
      onLongPress: () => _showLocalContextMenu(pe, episode),
    );
  }

  void _showLocalContextMenu(PinepodsEpisode pe, Episode episode) {
    final pageContext = context;
    final podcastId = pe.podcastId;
    showDialog(
      context: context,
      barrierColor: Colors.black.withOpacity(0.3),
      builder: (context) => EpisodeContextMenu(
        episode: pe,
        isDownloadedLocally: true,
        // Save/queue/complete act on the server via the episode's server id;
        // the local card doesn't track those flags, so no in-place update.
        onSave: () {
          Navigator.of(context).pop();
          _toggleSaveEpisode(pe, (_) {});
        },
        onRemoveSaved: () {
          Navigator.of(context).pop();
          _toggleSaveEpisode(pe, (_) {});
        },
        onQueue: () {
          Navigator.of(context).pop();
          _toggleQueueEpisode(pe, (_) {});
        },
        onQueueAt: (position) {
          Navigator.of(context).pop();
          _toggleQueueEpisode(pe, (_) {}, position: position);
        },
        onMarkComplete: () {
          Navigator.of(context).pop();
          _toggleMarkComplete(pe, (_) {});
        },
        onDeleteLocalDownload: () {
          Navigator.of(context).pop();
          _handleLocalEpisodeDelete(episode);
        },
        onDismiss: () => Navigator.of(context).pop(),
        onPodcastTap: (podcastId != null && podcastId > 0)
            ? () {
                Navigator.of(context).pop();
                navigateToPodcastById(
                  pageContext,
                  podcastId,
                  fallbackTitle: pe.podcastName,
                  fallbackArtwork: pe.episodeArtwork,
                );
              }
            : null,
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final episodeBloc = Provider.of<EpisodeBloc>(context);

    return StreamBuilder<BlocState>(
      stream: episodeBloc.downloads,
      builder: (context, snapshot) {
        final localDownloadsState = snapshot.data;
        Map<String, List<Episode>> currentLocalDownloadsByPodcast = {};

        if (localDownloadsState is BlocPopulatedState<List<Episode>>) {
          final currentLocalDownloads = localDownloadsState.results ?? [];
          currentLocalDownloadsByPodcast = _groupLocalEpisodesByPodcast(currentLocalDownloads);
        }

        // On-device episodes don't wait for the server, which may be unreachable.
        final isLoading = _isLoadingLocalDownloads ||
                         (localDownloadsState is BlocLoadingState) ||
                         (_isLoadingServerSummary && currentLocalDownloadsByPodcast.isEmpty);

        if (isLoading) {
          return const SliverFillRemaining(
            hasScrollBody: false,
            child: Center(child: PlatformProgressIndicator()),
          );
        }

        _filterLocalDownloads(currentLocalDownloadsByPodcast);

        if (_errorMessage != null) {
          if (_errorMessage!.isServerConnectionError || ConnectivityService.instance.isOffline) {
            return _buildOfflineDownloadsView(_filteredLocalDownloadsByPodcast);
          } else {
            return SliverFillRemaining(
              hasScrollBody: false,
              child: Center(
                child: Column(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: [
                    Icon(PhosphorIconsRegular.warningCircle, size: 64, color: Colors.red[300]),
                    const SizedBox(height: 16),
                    Text(
                      _errorMessage!.userFriendlyMessage,
                      textAlign: TextAlign.center,
                      style: Theme.of(context).textTheme.bodyLarge,
                    ),
                    const SizedBox(height: 16),
                    ElevatedButton(onPressed: _loadDownloads, child: Text(L.of(context)!.retry)),
                  ],
                ),
              ),
            );
          }
        }

        final showLocal = _typeFilter == DownloadTypeFilter.all || _typeFilter == DownloadTypeFilter.localOnly;
        final showServer = _typeFilter == DownloadTypeFilter.all || _typeFilter == DownloadTypeFilter.serverOnly;
        final visibleServer = showServer ? _serverPodcastSummaries : <PodcastDownloadSummary>[];
        final hasVisibleLocal = showLocal && _filteredLocalDownloadsByPodcast.isNotEmpty;
        final hasVisibleServer = visibleServer.isNotEmpty;
        final hasActiveFilters = _searchQuery.isNotEmpty || _typeFilter != DownloadTypeFilter.all;

        if (!hasVisibleLocal && !hasVisibleServer) {
          if (hasActiveFilters) {
            return MultiSliver(
              children: [
                ..._buildHeaderSlivers(),
                SliverToBoxAdapter(
                  child: SoftEmptyState(
                    icon: PhosphorIconsRegular.funnelSimpleX,
                    title: L.of(context)!.no_downloads_found,
                    body: _getNoResultsMessage(),
                    action: TextButton(onPressed: _clearAllFilters, child: Text(L.of(context)!.clear_filters)),
                  ),
                ),
              ],
            );
          } else {
            return MultiSliver(
              children: [
                SliverToBoxAdapter(child: _buildSectionHeader()),
                SliverFillRemaining(
                  hasScrollBody: false,
                  child: Center(
                    child: SoftEmptyState(
                      icon: PhosphorIconsRegular.downloadSimple,
                      title: L.of(context)!.no_downloads_yet,
                      body: L.of(context)!.downloads_empty_body,
                    ),
                  ),
                ),
              ],
            );
          }
        }

        return MultiSliver(
          children: [
            ..._buildHeaderSlivers(),
            _buildDownloadsList(visibleServer, hasVisibleLocal),
          ],
        );
      },
    );
  }

  /// Button linking to the offline action queue, with a live count of pending
  /// interactions waiting to sync.
  Widget _buildActionQueueButton() {
    final repository = Provider.of<PodcastBloc>(context, listen: false).podcastService.repository;

    return StreamBuilder<void>(
      stream: repository.pendingActionListener,
      builder: (context, _) {
        return FutureBuilder<int>(
          future: repository.getPendingActions().then((a) => a.length),
          builder: (context, snapshot) {
            final count = snapshot.data ?? 0;
            return IconButton(
              tooltip: count > 0 ? L.of(context)!.action_queue_pending(count) : L.of(context)!.action_queue,
              onPressed: () => Navigator.of(context).push(
                MaterialPageRoute(builder: (_) => const ActionQueue()),
              ),
              icon: Badge(
                isLabelVisible: count > 0,
                label: Text('$count'),
                child: Icon(
                  count > 0 ? PhosphorIconsRegular.warning : PhosphorIconsRegular.arrowsClockwise,
                  color: count > 0 ? Colors.orange[700] : null,
                ),
              ),
            );
          },
        );
      },
    );
  }

  Widget _buildSectionHeader() {
    return SoftSectionHeader(
      title: L.of(context)!.downloads,
      trailing: [
        _buildActionQueueButton(),
        IconButton(
          tooltip: L.of(context)!.download_activity,
          onPressed: () => Navigator.of(context).push(
            MaterialPageRoute(builder: (_) => const DownloadActivity()),
          ),
          icon: const Icon(PhosphorIconsRegular.clockCounterClockwise),
        ),
      ],
    );
  }

  List<Widget> _buildHeaderSlivers() {
    return [
      SliverToBoxAdapter(child: _buildSectionHeader()),
      ListToolbar.sliver(
        context,
        ListToolbar<DownloadSortDirection>(
          searchController: _searchController,
          searchHint: L.of(context)!.search_downloads,
          filters: [
            ToolbarFilter(
              label: L.of(context)!.filter_all,
              selected: _typeFilter == DownloadTypeFilter.all,
              onTap: () => _setTypeFilter(DownloadTypeFilter.all),
            ),
            ToolbarFilter(
              label: L.of(context)!.server,
              icon: PhosphorIconsRegular.cloud,
              selected: _typeFilter == DownloadTypeFilter.serverOnly,
              onTap: () => _setTypeFilter(DownloadTypeFilter.serverOnly),
            ),
            ToolbarFilter(
              label: L.of(context)!.on_device,
              icon: PhosphorIconsRegular.deviceMobile,
              selected: _typeFilter == DownloadTypeFilter.localOnly,
              onTap: () => _setTypeFilter(DownloadTypeFilter.localOnly),
            ),
          ],
          sortOptions: {
            DownloadSortDirection.newestFirst: L.of(context)!.sort_newest_first,
            DownloadSortDirection.oldestFirst: L.of(context)!.sort_oldest_first,
            DownloadSortDirection.titleAZ: L.of(context)!.sort_title_az,
            DownloadSortDirection.titleZA: L.of(context)!.sort_title_za,
          },
          sortValue: _sortDirection,
          onSort: _setSortDirection,
        ),
      ),
    ];
  }

  Widget _buildDownloadsList(List<PodcastDownloadSummary> serverSummaries, bool hasVisibleLocal) {
    return SliverList(
      delegate: SliverChildListDelegate([
        if (hasVisibleLocal) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 16, 16, 8),
            child: Row(
              children: [
                Icon(PhosphorIconsRegular.deviceMobile, color: Colors.green[600]),
                const SizedBox(width: 8),
                Text(
                  L.of(context)!.local_downloads,
                  style: Theme.of(context).textTheme.titleLarge?.copyWith(fontWeight: FontWeight.bold, color: Colors.green[600]),
                ),
              ],
            ),
          ),
          ..._flattenLocalDownloads(_filteredLocalDownloadsByPodcast).map(_buildLocalEpisodeCard),
        ],

        if (serverSummaries.isNotEmpty) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 24, 16, 8),
            child: Row(
              children: [
                Icon(PhosphorIconsFill.cloudArrowDown, color: Colors.blue[600]),
                const SizedBox(width: 8),
                Text(
                  L.of(context)!.server_downloads_title,
                  style: Theme.of(context).textTheme.titleLarge?.copyWith(fontWeight: FontWeight.bold, color: Colors.blue[600]),
                ),
              ],
            ),
          ),
          ...serverSummaries.map((summary) => _buildServerPodcastDropdown(summary)).toList(),
        ],

        const SizedBox(height: 100),
      ]),
    );
  }

  String _getNoResultsMessage() {
    final l = L.of(context)!;
    final hasQuery = _searchQuery.isNotEmpty;
    if (_typeFilter == DownloadTypeFilter.serverOnly) {
      return hasQuery ? l.no_server_downloads_match_query(_searchQuery) : l.no_server_downloads;
    }
    if (_typeFilter == DownloadTypeFilter.localOnly) {
      return hasQuery ? l.no_local_downloads_match_query(_searchQuery) : l.no_local_downloads;
    }
    return hasQuery ? l.no_downloads_match_query(_searchQuery) : l.no_downloads_match_filters;
  }

  Future<void> _playServerEpisode(PinepodsEpisode episode) async {
    try {
      log.info('Playing server episode: ${episode.episodeTitle}');
      final audioService = GlobalServices.pinepodsAudioService;
      if (audioService == null) {
        _showErrorSnackBar(L.of(context)!.audio_service_not_available);
        return;
      }
      // Route through the unified PinePods path. The audio service prefers an
      // on-device download when one exists, otherwise streams the server's
      // downloaded copy (these episodes carry downloaded == true), falling back
      // to the source URL — so no source branching is needed here.
      await playPinepodsEpisodeWithOptionalFullScreen(
        context,
        audioService,
        episode,
        resume: true,
      );
      log.info('Successfully started server episode playback');
    } catch (e) {
      log.severe('Error playing server episode: $e');
      _showErrorSnackBar(L.current.failed_to_play_episode(e.toString()));
    }
  }

  Future<void> _playLocalEpisode(Episode episode) async {
    try {
      log.info('Playing local episode: ${episode.title}');
      final audioService = GlobalServices.pinepodsAudioService;
      if (audioService == null) {
        _showErrorSnackBar(L.of(context)!.audio_service_not_available);
        return;
      }
      // Play through the unified PinePods path so position/duration tracking and
      // interaction recording work the same as for server episodes.
      final pe = LocalDownloadUtils.toPinepodsEpisode(episode);
      await playPinepodsEpisodeWithOptionalFullScreen(
        context,
        audioService,
        pe,
        resume: true,
      );
      log.info('Successfully started local episode playback');
    } catch (e) {
      log.severe('Error playing local episode: $e');
      _showErrorSnackBar(L.current.failed_to_play_episode(e.toString()));
    }
  }

  Widget _buildOfflineDownloadsView(Map<String, List<Episode>> localDownloadsByPodcast) {
    final warn = Colors.orange[700]!;
    return MultiSliver(
      children: [
        SliverToBoxAdapter(
          child: Container(
            margin: const EdgeInsets.fromLTRB(16, 12, 16, 4),
            padding: const EdgeInsets.fromLTRB(16, 12, 8, 12),
            decoration: BoxDecoration(
              color: warn.withOpacity(0.12),
              borderRadius: BorderRadius.circular(16),
            ),
            child: Row(
              children: [
                Icon(PhosphorIconsRegular.cloudSlash, color: warn, size: 22),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(L.of(context)!.offline, style: TextStyle(fontWeight: FontWeight.w700, color: warn, fontSize: 15)),
                      const SizedBox(height: 2),
                      Text(L.of(context)!.server_unavailable_showing_local,
                          style: TextStyle(color: warn, fontSize: 13)),
                    ],
                  ),
                ),
                TextButton(
                  onPressed: () {
                    setState(() { _errorMessage = null; });
                    _loadDownloads();
                  },
                  style: TextButton.styleFrom(foregroundColor: warn),
                  child: Text(L.of(context)!.retry),
                ),
              ],
            ),
          ),
        ),
        ..._buildHeaderSlivers(),
        if (localDownloadsByPodcast.isEmpty)
          SliverFillRemaining(
            hasScrollBody: false,
            child: Center(
              child: SoftEmptyState(
                icon: PhosphorIconsRegular.cloudSlash,
                title: L.of(context)!.no_downloads_on_device,
                body: L.of(context)!.no_downloads_on_device_body,
              ),
            ),
          )
        else
          SliverList(
            delegate: SliverChildListDelegate([
              ..._flattenLocalDownloads(localDownloadsByPodcast).map(_buildLocalEpisodeCard),
              const SizedBox(height: 100),
            ]),
          ),
      ],
    );
  }
}
