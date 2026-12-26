// CarPlay service for iOS using flutter_carplay
// Provides browsing interface matching Android Auto structure

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:flutter_carplay/flutter_carplay.dart';
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/home_data.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart' show AudioPlayerService, AudioState;
import 'package:pinepods_mobile/services/carplay/carplay_artwork.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/utils/thumbnail.dart';

/// Service that provides content for CarPlay browsing
/// Mirrors the functionality of MediaBrowserHelper on Android Auto
class CarPlayService {
  final log = Logger('CarPlayService');
  final Repository repository;
  final SettingsService settingsService;
  final AudioPlayerService audioPlayerService;
  PinepodsService? pinepodsService;

  final FlutterCarplay _flutterCarplay = FlutterCarplay();
  final CarPlayArtwork _artwork = CarPlayArtwork();
  bool _isConnected = false;

  /// Whether CarPlay is connected, for features that behave differently in
  /// the car.
  static bool connected = false;
  bool _isSettingUp = false;  // Guard against concurrent setup
  bool _refreshPending = false;  // A refresh asked for while one was running
  Timer? _refreshRetryTimer;  // Retries the initial load until credentials hydrate

  /// True once we have everything needed to fetch content from the server.
  bool get _isReady =>
      pinepodsService != null && settingsService.pinepodsUserId != null;

  // Note: We use FlutterCarplay.showSharedNowPlaying() instead of a custom method channel
  // because flutter_carplay manages its own template stack and interface controller

  // Store tab templates for updating
  CPListTemplate? _homeTab;
  CPListTemplate? _savedTab;
  CPListTemplate? _nowPlayingTab;
  CPTabBarTemplate? _rootTemplate;

  // Playback state tracking
  StreamSubscription? _playbackSubscription;
  AudioState _currentPlaybackState = AudioState.none;
  int? _homeEpisodeId;  // Playing episode the Home tab was last built around

  /// Most Up Next artwork a CarPlay image row can show.
  static const _upNextRowLimit = 8;

  int? get _playingEpisodeId => GlobalServices.pinepodsAudioService?.currentEpisodeId;

  CarPlayService({
    required this.repository,
    required this.settingsService,
    required this.audioPlayerService,
  }) {
    if (Platform.isIOS) {
      _setupCarPlay();
      _setupPlaybackListener();
    }
  }

  void setPinepodsService(PinepodsService? service) {
    pinepodsService = service;
    log.info('PinepodsService reference set for CarPlay');
    if (_isConnected) {
      _refreshDynamicTabs();
    }
  }

  void _setupCarPlay() {
    log.info('Setting up CarPlay connection listener');

    // Pre-set root template immediately — the plugin stores it statically so that when
    // templateApplicationScene(_:didConnect:) fires natively it applies it right away
    // without waiting for any round-trip through Dart.
    _setInitialRootTemplate();

    _flutterCarplay.addListenerOnConnectionChange((status) async {
      log.info('CarPlay connection status: $status');
      if (status == ConnectionStatusTypes.connected) {
        if (_isConnected) {
          log.info('CarPlay already connected, ignoring duplicate callback');
          return;
        }
        _isConnected = true;
        connected = true;
        _setupNowPlayingTemplate();
        // Refresh dynamic tab content now that we have a live connection
        await _refreshDynamicTabs();
        await _refreshNowPlayingTab();
      } else if (status == ConnectionStatusTypes.disconnected) {
        _isConnected = false;
        connected = false;
        _isSettingUp = false;
        _refreshPending = false;
        _refreshRetryTimer?.cancel();
        // Don't clear _rootTemplate — native side keeps it and re-applies on reconnect
      }
    });
  }

  void _setInitialRootTemplate() {
    log.info('Pre-setting CarPlay root template');

    _homeTab = CPListTemplate(
      sections: [],
      title: L.current.nav_home,
      systemIcon: 'house.fill',
      emptyViewTitleVariants: ['Loading…'],
      emptyViewSubtitleVariants: ['Episodes loading'],
    );

    _savedTab = CPListTemplate(
      sections: [],
      title: L.current.saved,
      systemIcon: 'bookmark.fill',
      emptyViewTitleVariants: ['Loading…'],
      emptyViewSubtitleVariants: ['Saved episodes loading'],
    );

    _nowPlayingTab = _createNowPlayingTab();

    _rootTemplate = CPTabBarTemplate(
      templates: [
        _homeTab!,
        _nowPlayingTab!,
        _savedTab!,
        _createMoreTab(),
      ],
    );

    FlutterCarplay.setRootTemplate(rootTemplate: _rootTemplate!, animated: false);
    log.info('CarPlay root template pre-set successfully');
  }

  Future<void> _refreshDynamicTabs() async {
    // Run again once the current refresh finishes, so an episode change during
    // a refresh still updates Up Next.
    if (_isSettingUp) {
      _refreshPending = true;
      return;
    }

    // If credentials/services aren't ready yet, leave the tabs showing their
    // "Loading…" empty view (rather than overwriting them with a genuinely-empty
    // section) and retry shortly. This avoids the "no episodes" flash when the
    // car connects before login/settings have hydrated.
    if (!_isReady) {
      log.info('CarPlay not ready to load content yet, will retry');
      _scheduleRefreshRetry();
      return;
    }

    _isSettingUp = true;
    _refreshRetryTimer?.cancel();
    log.info('Refreshing CarPlay dynamic tab content');

    try {
      // Home: Up Next artwork row, then current/recent episodes
      _homeEpisodeId = _playingEpisodeId;
      final upNext = await _loadUpNext();
      final currentItems = await _loadCurrentEpisodes();
      if (_homeTab != null) {
        await _flutterCarplay.updateListTemplateSections(
          elementId: _homeTab!.uniqueId,
          sections: [
            if (upNext.isNotEmpty) CPListSection(items: [_buildUpNextRow(upNext)]),
            if (currentItems.isNotEmpty) CPListSection(items: currentItems),
          ],
        );
      }

      // Update Saved tab
      final savedItems = await _loadSavedEpisodes();
      if (_savedTab != null) {
        await _flutterCarplay.updateListTemplateSections(
          elementId: _savedTab!.uniqueId,
          sections: savedItems.isEmpty ? [] : [CPListSection(items: savedItems)],
        );
      }
    } catch (e) {
      log.warning('Failed to refresh dynamic CarPlay tabs: $e');
    } finally {
      _isSettingUp = false;
    }
    if (_refreshPending && _isConnected) {
      _refreshPending = false;
      await _refreshDynamicTabs();
    }
  }

  /// Retry loading the tabs once credentials/services become available. Only
  /// runs while connected; stops itself once ready or on disconnect.
  void _scheduleRefreshRetry() {
    _refreshRetryTimer?.cancel();
    _refreshRetryTimer = Timer.periodic(const Duration(seconds: 2), (timer) {
      if (!_isConnected) {
        timer.cancel();
        return;
      }
      if (_isReady) {
        timer.cancel();
        _refreshDynamicTabs();
      }
    });
  }

  void _setupPlaybackListener() {
    // Listen to playback state changes - only log on actual changes
    _playbackSubscription = audioPlayerService.playingState?.listen((state) {
      if (state != _currentPlaybackState) {
        _currentPlaybackState = state;
        if (_isConnected) {
          log.info('Playback state changed to $state');
          // The native audio player handles updating MPNowPlayingInfoCenter
          // which CarPlay uses to display now playing info. Refresh the Now
          // Playing tab so it reflects the current episode / play state.
          _refreshNowPlayingTab();
          // A new episode changes what's Up Next on the Home tab.
          if (_playingEpisodeId != _homeEpisodeId) _refreshDynamicTabs();
        }
      }
    });
  }

  void _setupNowPlayingTemplate() {
    log.info('Setting up Now Playing - using system now playing screen');
    // The now playing info is handled by the native audio player via MPNowPlayingInfoCenter
    // flutter_carplay provides showSharedNowPlaying() to navigate to the system now playing screen
  }

  /// Show the now playing screen in CarPlay
  /// Uses CPGridTemplate for a proper button-centered layout
  Future<void> showNowPlaying() async {
    if (_isConnected && audioPlayerService.nowPlaying != null) {
      log.info('Showing CarPlay now playing screen');
      _showNowPlayingGrid();
    }
  }

  bool get _isPlaying => _currentPlaybackState == AudioState.playing;

  /// Push the native CPNowPlayingTemplate.shared via flutter_carplay
  /// This shows the proper CarPlay Now Playing UI with artwork, progress, and controls
  Future<void> _showNowPlayingGrid() async {
    log.info('Pushing CPNowPlayingTemplate.shared via flutter_carplay');
    try {
      // Debug: Check what's in MPNowPlayingInfoCenter before showing the template
      final nativeService = audioPlayerService as dynamic;
      if (nativeService.getNowPlayingInfo != null) {
        try {
          final nowPlayingInfo = await nativeService.getNowPlayingInfo();
          log.info('MPNowPlayingInfoCenter state: $nowPlayingInfo');
        } catch (e) {
          log.warning('Could not get now playing info: $e');
        }
      }

      // Ensure CarPlay Now Playing template is configured before showing
      try {
        await nativeService.configureCarPlayNowPlaying();
      } catch (e) {
        log.warning('Could not configure CarPlay Now Playing: $e');
      }

      // Use flutter_carplay's built-in method which properly manages the template stack
      final result = await FlutterCarplay.showSharedNowPlaying(animated: true);
      if (result) {
        log.info('Now Playing template shown successfully via flutter_carplay');
      } else {
        log.warning('flutter_carplay showSharedNowPlaying returned false, using fallback');
        _showNowPlayingList();
      }
    } catch (e) {
      log.severe('Error showing Now Playing via flutter_carplay: $e');
      // Fall back to list template if native fails
      _showNowPlayingList();
    }
  }

  /// Fallback list-based Now Playing screen
  void _showNowPlayingList() {
    final episode = audioPlayerService.nowPlaying;
    if (episode == null) {
      log.warning('No episode playing, cannot show Now Playing');
      return;
    }

    final isPlaying = _isPlaying;

    // Format current position and duration
    final positionState = audioPlayerService.playPosition?.value;
    final position = positionState?.position.inMilliseconds ?? 0;
    final duration = episode.duration > 0 ? episode.duration : 1;
    final positionMin = (position ~/ 60000);
    final positionSec = ((position % 60000) ~/ 1000);
    final durationMin = (duration ~/ 60000);
    final durationSec = ((duration % 60000) ~/ 1000);
    final progress = duration > 0 ? (position / duration * 100).round() : 0;

    // Create progress bar visualization
    final progressBarLength = 15;
    final filledLength = (progress / 100 * progressBarLength).round();
    final progressBar = '${'●' * filledLength}${'○' * (progressBarLength - filledLength)}';

    final template = CPListTemplate(
      sections: [
        CPListSection(
          items: [
            // Episode info with artwork and progress
            CPListItem(
              text: episode.title ?? L.current.unknown_episode,
              detailText: '${episode.podcast ?? ''}\n$progressBar $progress%\n$positionMin:${positionSec.toString().padLeft(2, '0')} / $durationMin:${durationSec.toString().padLeft(2, '0')}',
              image: _artwork.image(episode.imageUrl),
              playbackProgress: duration > 0 ? position / duration : null,
              isPlaying: isPlaying,
              playingIndicatorLocation: CPListItemPlayingIndicatorLocation.trailing,
            ),
            // Play/Pause - no screen refresh, just toggle
            CPListItem(
              text: isPlaying ? '⏸  ${L.current.pause}' : '▶  ${L.current.play}',
              detailText: isPlaying ? L.current.car_tap_to_pause : L.current.car_tap_to_play,
              onPress: (complete, item) async {
                if (_isPlaying) {
                  await audioPlayerService.pause();
                } else {
                  await audioPlayerService.play();
                }
                complete();
              },
            ),
            // Rewind
            CPListItem(
              text: '⏪  ${L.current.rewind_seconds(settingsService.rewindInterval)}',
              onPress: (complete, item) async {
                await audioPlayerService.rewind();
                complete();
              },
            ),
            // Fast forward
            CPListItem(
              text: '⏩  ${L.current.forward_seconds(settingsService.fastForwardInterval)}',
              onPress: (complete, item) async {
                await audioPlayerService.fastForward();
                complete();
              },
            ),
          ],
        ),
      ],
      title: L.current.now_playing,
      systemIcon: 'play.circle.fill',
    );

    FlutterCarplay.push(template: template, animated: true);
    log.info('List Now Playing screen shown for: ${episode.title}');
  }

  // MARK: - Tab Creation

  CPListTemplate _createNowPlayingTab() {
    log.info('Creating Now Playing tab');

    return CPListTemplate(
      sections: _buildNowPlayingSections(),
      title: L.current.now_playing,
      systemIcon: 'play.circle.fill',
      emptyViewTitleVariants: ['Nothing Playing'],
      emptyViewSubtitleVariants: ['Start playing an episode'],
    );
  }

  /// The Now Playing tab shows the current episode directly (no intermediate
  /// "Open Now Playing" button). Tapping the episode opens the full CarPlay
  /// player. When nothing is playing the tab shows its empty view.
  List<CPListSection> _buildNowPlayingSections() {
    final nowPlaying = audioPlayerService.nowPlaying;
    if (nowPlaying == null) {
      return [];
    }

    return [
      CPListSection(
        items: [
          CPListItem(
            text: nowPlaying.title ?? L.current.unknown_episode,
            detailText: nowPlaying.podcast ?? L.current.unknown_podcast,
            image: _artwork.image(nowPlaying.imageUrl),
            onPress: (complete, item) async {
              log.info('Now Playing tab item pressed - opening player');
              _showNowPlayingGrid();
              complete();
            },
            playingIndicatorLocation: CPListItemPlayingIndicatorLocation.trailing,
            isPlaying: _isPlaying,
          ),
        ],
      ),
    ];
  }

  /// Refresh the Now Playing tab so it reflects the currently-playing episode.
  Future<void> _refreshNowPlayingTab() async {
    if (_nowPlayingTab == null) return;
    try {
      await _artwork.prefetch([audioPlayerService.nowPlaying?.imageUrl]);
      await _flutterCarplay.updateListTemplateSections(
        elementId: _nowPlayingTab!.uniqueId,
        sections: _buildNowPlayingSections(),
      );
    } catch (e) {
      log.warning('Failed to refresh Now Playing tab: $e');
    }
  }

  CPListTemplate _createMoreTab() {
    // Create the "More" submenu items
    // Now Playing and Saved are top-level tabs, so not included here
    final moreItems = [
      CPListItem(
        text: L.current.queue,
        detailText: L.current.car_up_next,
        onPress: (complete, item) {
          _showQueue();
          complete();
        },
        accessoryType: CPListItemAccessoryType.disclosureIndicator,
      ),
      CPListItem(
        text: L.current.downloads,
        detailText: L.current.car_downloaded_episodes,
        onPress: (complete, item) {
          _showDownloads();
          complete();
        },
        accessoryType: CPListItemAccessoryType.disclosureIndicator,
      ),
      CPListItem(
        text: L.current.history,
        detailText: L.current.car_recently_played,
        onPress: (complete, item) {
          _showHistory();
          complete();
        },
        accessoryType: CPListItemAccessoryType.disclosureIndicator,
      ),
      CPListItem(
        text: L.current.podcasts,
        detailText: L.current.car_your_subscriptions,
        onPress: (complete, item) {
          _showPodcasts();
          complete();
        },
        accessoryType: CPListItemAccessoryType.disclosureIndicator,
      ),
      CPListItem(
        text: L.current.playlists,
        detailText: L.current.car_your_playlists,
        onPress: (complete, item) {
          _showPlaylists();
          complete();
        },
        accessoryType: CPListItemAccessoryType.disclosureIndicator,
      ),
    ];

    return CPListTemplate(
      sections: [CPListSection(items: moreItems)],
      title: L.current.more_label,
      systemIcon: 'ellipsis.circle.fill',
    );
  }

  // MARK: - Content Loading

  Future<List<CPListItem>> _loadCurrentEpisodes() async {
    log.info('Loading current episodes for CarPlay');

    try {
      final items = <CPListItem>[];
      final episodes = <Episode>[];

      // Get the currently playing episode - add as special "Now Playing" item
      final nowPlaying = audioPlayerService.nowPlaying;
      await _artwork.prefetch([nowPlaying?.imageUrl]);
      if (nowPlaying != null) {
        // Add a "Now Playing" header item that navigates to the now playing screen
        items.add(CPListItem(
          text: '▶ ${L.current.now_playing}',
          detailText: nowPlaying.title ?? L.current.unknown_episode,
          image: _artwork.image(nowPlaying.imageUrl),
          onPress: (complete, item) async {
            log.info('Now Playing item pressed - navigating to Now Playing screen');
            _showNowPlayingGrid();
            complete();
          },
          playingIndicatorLocation: CPListItemPlayingIndicatorLocation.trailing,
        ));
        episodes.add(nowPlaying);
      }

      // Also get recent/home episodes if available
      if (pinepodsService != null && settingsService.pinepodsUserId != null) {
        try {
          final homeData = await pinepodsService!.getHomeOverview(settingsService.pinepodsUserId!);
          // The playing episode's guid is its feed URL, so match it by id.
          final playingId = _playingEpisodeId;
          bool listed(int id) => id == playingId || episodes.any((e) => e.guid == 'pinepods_$id');
          // Add in-progress episodes first (limit to 5 for initial load)
          for (final ep in homeData.inProgressEpisodes.take(5)) {
            if (!listed(ep.episodeId)) {
              episodes.add(_convertHomeEpisode(ep));
            }
          }
          // Then recent episodes (limit to 10 total for CarPlay - keep it light)
          final remainingSlots = 10 - episodes.length;
          for (final ep in homeData.recentEpisodes.take(remainingSlots)) {
            if (!listed(ep.episodeId)) {
              episodes.add(_convertHomeEpisode(ep));
            }
          }
        } catch (e) {
          log.warning('Failed to get home data: $e');
        }
      }

      // Add episode items (skip the first one if it's the now playing episode)
      await _artwork.prefetch(episodes.map((ep) => ep.imageUrl));
      final startIndex = nowPlaying != null ? 1 : 0;
      for (var i = startIndex; i < episodes.length; i++) {
        try {
          items.add(_createEpisodeItem(episodes[i]));
        } catch (e) {
          log.warning('Failed to create item for ${episodes[i].title}: $e');
        }
      }
      log.info('Loaded ${items.length} current items');
      return items;
    } catch (e) {
      log.severe('Failed to load current episodes: $e');
      return [];
    }
  }

  Future<List<CPListItem>> _episodeItems(Iterable<PinepodsEpisode> episodes) async {
    final converted = episodes.map(_convertPinepodsEpisode).toList();
    await _artwork.prefetch(converted.map((ep) => ep.imageUrl));
    return converted.map(_createEpisodeItem).toList();
  }

  Future<List<CPListItem>> _loadSavedEpisodes() async {
    final items = <CPListItem>[];
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      try {
        final saved = await pinepodsService!.getSavedEpisodes(settingsService.pinepodsUserId!);
        items.addAll(await _episodeItems(saved.take(50)));
        log.info('Loaded ${items.length} saved episodes');
      } catch (e) {
        log.warning('Failed to load saved episodes: $e');
      }
    }
    return items;
  }

  /// The server queue minus the playing episode and finished ones, in queue
  /// order. The queue lives on the server; the local queue is no longer used.
  Future<List<PinepodsEpisode>> _loadUpNext() async {
    if (!_isReady) return [];
    try {
      final queue = await pinepodsService!.getQueuedEpisodes(settingsService.pinepodsUserId!);
      final upNext = upNextFrom(queue, playingEpisodeId: _playingEpisodeId, limit: _upNextRowLimit);
      await _artwork.prefetch(upNext.map((ep) => serverImageUrl(ep.episodeArtwork)));
      return upNext;
    } catch (e) {
      log.warning('Failed to load Up Next: $e');
      return [];
    }
  }

  @visibleForTesting
  static List<PinepodsEpisode> upNextFrom(List<PinepodsEpisode> queue, {int? playingEpisodeId, int? limit}) {
    final upNext = queue.where((ep) => ep.episodeId != playingEpisodeId && !ep.completed);
    return (limit == null ? upNext : upNext.take(limit)).toList();
  }

  /// Artwork row of Up Next episodes: tapping artwork plays that episode,
  /// tapping the row title opens the full queue.
  CPListImageRowItem _buildUpNextRow(List<PinepodsEpisode> upNext) {
    final episodes = upNext.map(_convertPinepodsEpisode).toList();
    return CPListImageRowItem(
      text: L.current.up_next_queue_label,
      // iOS before 26
      gridImages: episodes.map((ep) => _artwork.image(ep.imageUrl) ?? '').toList(),
      imageTitles: episodes.map((ep) => _sanitizeForCarPlay(ep.title)).toList(),
      // iOS 26+
      elements: episodes
          .map((ep) => CPListImageRowItemRowElement(
                image: _artwork.image(ep.imageUrl) ?? '',
                title: _sanitizeForCarPlay(ep.title),
                subtitle: _sanitizeForCarPlay(ep.podcast),
              ))
          .toList(),
      onPress: (complete, item) {
        _showQueue();
        complete();
      },
      onItemPress: (complete, item, index) async {
        if (index != null && index >= 0 && index < episodes.length) {
          await _playEpisode(episodes[index]);
        }
        complete();
      },
    );
  }

  // MARK: - More Submenu Navigation

  void _showQueue() async {
    log.info('Showing queue');

    final template = CPListTemplate(
      sections: [],
      title: L.current.queue,
      systemIcon: 'list.bullet',
      emptyViewTitleVariants: ['Queue Empty'],
      emptyViewSubtitleVariants: ['Add episodes to your queue'],
    );

    FlutterCarplay.push(template: template, animated: true);

    if (!_isReady) return;
    try {
      final queue = await pinepodsService!.getQueuedEpisodes(settingsService.pinepodsUserId!);
      final items = await _episodeItems(queue.take(50));

      await _flutterCarplay.updateListTemplateSections(
        elementId: template.uniqueId,
        sections: items.isEmpty ? [] : [CPListSection(items: items)],
      );
      log.info('Loaded ${items.length} queue items');
    } catch (e) {
      log.warning('Failed to load queue: $e');
    }
  }

  void _showDownloads() async {
    log.info('Showing downloads');

    final template = CPListTemplate(
      sections: [],
      title: L.current.downloads,
      systemIcon: 'arrow.down.circle.fill',
      emptyViewTitleVariants: ['No Downloads'],
      emptyViewSubtitleVariants: ['Downloaded episodes appear here'],
    );

    FlutterCarplay.push(template: template, animated: true);

    try {
      final downloads = await repository.findDownloads();
      final items = downloads.take(50).map((ep) => _createEpisodeItem(ep)).toList();

      await _flutterCarplay.updateListTemplateSections(
        elementId: template.uniqueId,
        sections: items.isEmpty ? [] : [CPListSection(items: items)],
      );
      log.info('Loaded ${items.length} downloads');
    } catch (e) {
      log.warning('Failed to load downloads: $e');
    }
  }

  void _showHistory() async {
    log.info('Showing history');

    final template = CPListTemplate(
      sections: [],
      title: L.current.history,
      systemIcon: 'clock.fill',
      emptyViewTitleVariants: ['No History'],
      emptyViewSubtitleVariants: ['Your listening history will appear here'],
    );

    FlutterCarplay.push(template: template, animated: true);

    // Load history
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      try {
        final history = await pinepodsService!.getUserHistory(settingsService.pinepodsUserId!);
        final items = await _episodeItems(history.take(50));

        await _flutterCarplay.updateListTemplateSections(
          elementId: template.uniqueId,
          sections: items.isEmpty ? [] : [CPListSection(items: items)],
        );
        log.info('Loaded ${items.length} history items');
      } catch (e) {
        log.warning('Failed to load history: $e');
      }
    }
  }

  void _showPodcasts() async {
    log.info('Showing podcasts');

    final template = CPListTemplate(
      sections: [],
      title: L.current.podcasts,
      systemIcon: 'mic.fill',
      emptyViewTitleVariants: ['No Podcasts'],
      emptyViewSubtitleVariants: ['Subscribe to podcasts to see them here'],
    );

    FlutterCarplay.push(template: template, animated: true);

    // Load podcasts
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      try {
        final podcasts = await pinepodsService!.getUserPodcasts(settingsService.pinepodsUserId!);
        final items = <CPListItem>[];
        // No limit needed without images
        for (final podcast in podcasts) {
          try {
            // Clean the title - remove any problematic characters
            final cleanTitle = _sanitizeForCarPlay(podcast.title);

            items.add(CPListItem(
              text: cleanTitle.isNotEmpty ? cleanTitle : L.current.unknown_podcast,
              detailText: L.current.podcast,
              // Images disabled - loading many podcast images crashes CarPlay
              image: null,
              onPress: (complete, item) {
                final podcastId = podcast.id?.toString() ?? '';
                _showPodcastEpisodes(podcastId, podcast.title);
                complete();
              },
              accessoryType: CPListItemAccessoryType.disclosureIndicator,
            ));
          } catch (e) {
            log.warning('Failed to create podcast item for ${podcast.title}: $e');
          }
        }

        log.info('Created ${items.length} podcast items, updating template...');

        // Small delay to let UI settle before updating
        await Future.delayed(const Duration(milliseconds: 100));

        await _flutterCarplay.updateListTemplateSections(
          elementId: template.uniqueId,
          sections: items.isEmpty ? [] : [CPListSection(items: items)],
        );
        log.info('Template updated with ${items.length} podcasts');
      } catch (e, stackTrace) {
        log.severe('Failed to load podcasts: $e');
        log.severe('Stack trace: $stackTrace');
      }
    }
  }

  /// Sanitize text for CarPlay display - remove HTML, newlines, and limit length
  String _sanitizeForCarPlay(String? text) {
    if (text == null || text.isEmpty) return '';

    // Remove HTML tags
    var clean = text.replaceAll(RegExp(r'<[^>]*>'), '');
    // Replace newlines and multiple spaces with single space
    clean = clean.replaceAll(RegExp(r'\s+'), ' ');
    // Trim
    clean = clean.trim();
    // Limit length
    if (clean.length > 100) {
      clean = '${clean.substring(0, 100)}...';
    }
    return clean;
  }

  void _showPodcastEpisodes(String podcastId, String title) async {
    log.info('Showing episodes for podcast: $podcastId');

    final template = CPListTemplate(
      sections: [],
      title: title,
      systemIcon: 'list.bullet',
      emptyViewTitleVariants: ['No Episodes'],
      emptyViewSubtitleVariants: ['No episodes found'],
    );

    FlutterCarplay.push(template: template, animated: true);

    // Load podcast episodes
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      try {
        final numericId = podcastId.replaceAll(RegExp(r'[^0-9]'), '');
        final id = int.tryParse(numericId);
        if (id != null) {
          final episodes = await pinepodsService!.getPodcastEpisodes(settingsService.pinepodsUserId!, id);
          final items = await _episodeItems(episodes);

          await _flutterCarplay.updateListTemplateSections(
            elementId: template.uniqueId,
            sections: items.isEmpty ? [] : [CPListSection(items: items)],
          );
          log.info('Loaded ${items.length} podcast episodes');
        }
      } catch (e) {
        log.warning('Failed to load podcast episodes: $e');
      }
    }
  }

  void _showPlaylists() async {
    log.info('Showing playlists');

    final template = CPListTemplate(
      sections: [],
      title: L.current.playlists,
      systemIcon: 'music.note.list',
      emptyViewTitleVariants: ['No Playlists'],
      emptyViewSubtitleVariants: ['Create playlists to see them here'],
    );

    FlutterCarplay.push(template: template, animated: true);

    // Load playlists
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      try {
        final playlists = await pinepodsService!.getUserPlaylists(settingsService.pinepodsUserId!);
        final items = playlists.map((playlist) => CPListItem(
          text: playlist.name,
          detailText: L.current.episodes_count(playlist.episodeCount ?? 0),
          onPress: (complete, item) {
            _showPlaylistEpisodes(playlist.playlistId.toString(), playlist.name);
            complete();
          },
          accessoryType: CPListItemAccessoryType.disclosureIndicator,
        )).toList();

        await _flutterCarplay.updateListTemplateSections(
          elementId: template.uniqueId,
          sections: items.isEmpty ? [] : [CPListSection(items: items)],
        );
        log.info('Loaded ${items.length} playlists');
      } catch (e) {
        log.warning('Failed to load playlists: $e');
      }
    }
  }

  void _showPlaylistEpisodes(String playlistId, String title) async {
    log.info('Showing episodes for playlist: $playlistId');

    final template = CPListTemplate(
      sections: [],
      title: title,
      systemIcon: 'list.bullet',
      emptyViewTitleVariants: ['No Episodes'],
      emptyViewSubtitleVariants: ['No episodes in this playlist'],
    );

    FlutterCarplay.push(template: template, animated: true);

    // Load playlist episodes
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      try {
        final id = int.tryParse(playlistId);
        if (id != null) {
          final response = await pinepodsService!.getPlaylistEpisodes(settingsService.pinepodsUserId!, id);
          final items = await _episodeItems(response.episodes);

          await _flutterCarplay.updateListTemplateSections(
            elementId: template.uniqueId,
            sections: items.isEmpty ? [] : [CPListSection(items: items)],
          );
          log.info('Loaded ${items.length} playlist episodes');
        }
      } catch (e) {
        log.warning('Failed to load playlist episodes: $e');
      }
    }
  }

  // MARK: - Item Creation

  CPListItem _createEpisodeItem(Episode episode) {
    try {
      // Format duration and progress
      String subtitle = episode.podcast ?? L.current.unknown_podcast;
      if (episode.duration > 0) {
        final durationSec = episode.duration ~/ 1000;
        final minutes = durationSec ~/ 60;
        final seconds = durationSec % 60;

        if (episode.position > 0) {
          final positionSec = episode.position ~/ 1000;
          final posMinutes = positionSec ~/ 60;
          final posSeconds = positionSec % 60;
          final percent = ((episode.position / episode.duration) * 100).round();
          subtitle += ' • ${posMinutes}:${posSeconds.toString().padLeft(2, '0')} / ${minutes}:${seconds.toString().padLeft(2, '0')} ($percent%)';
        } else {
          subtitle += ' • ${minutes}:${seconds.toString().padLeft(2, '0')}';
        }
      }

      return CPListItem(
        text: episode.title ?? L.current.unknown_episode,
        detailText: subtitle,
        image: episode.imageUrl?.isNotEmpty == true ? _artwork.image(episode.imageUrl) : null,
        onPress: (complete, item) {
          _playEpisode(episode);
          complete();
        },
        playingIndicatorLocation: CPListItemPlayingIndicatorLocation.trailing,
      );
    } catch (e) {
      log.warning('Failed to create episode item for ${episode.title}: $e');
      return CPListItem(
        text: episode.title ?? L.current.unknown_episode,
        detailText: episode.podcast ?? L.current.unknown_podcast,
        onPress: (complete, item) {
          _playEpisode(episode);
          complete();
        },
      );
    }
  }

  // MARK: - Playback

  Future<void> _playEpisode(Episode episode) async {
    log.info('Playing episode from CarPlay: ${episode.title}');

    // PinePods episodes go through the same path as the app UI and Android
    // Auto, so progress is tracked and synced. Playing them straight on the
    // native player would leave the server position untouched for the whole
    // drive, and pause would sync against whatever episode the app last played.
    final pinepodsAudioService = GlobalServices.pinepodsAudioService;
    final pinepodsEpisode = toPinepodsEpisode(episode);
    if (pinepodsAudioService != null && pinepodsEpisode != null) {
      try {
        await pinepodsAudioService.playPinepodsEpisode(pinepodsEpisode: pinepodsEpisode, resume: true);
        log.info('Started playback from CarPlay: ${episode.title}');
      } catch (e) {
        log.severe('Failed to play episode from CarPlay: $e');
      }
      return;
    }

    // Local-first: episodes converted from PinepodsEpisode/HomeEpisode carry a
    // 'pinepods_<id>' guid but no downloadState, so they'd stream even when a
    // local copy exists. Resolve the on-device download here before playing.
    if (episode.downloadState != DownloadState.downloaded) {
      final idStr = episode.guid.replaceFirst('pinepods_', '').split('_').first;
      final episodeId = int.tryParse(idStr);
      if (episodeId != null) {
        final local = await audioPlayerService.findDownloadedEpisode(episodeId);
        if (local != null) {
          episode.downloadState = DownloadState.downloaded;
          episode.filepath = local.filepath;
          episode.filename = local.filename;
          log.info('CarPlay using local download for episode $episodeId');
        }
      }
    }

    log.info('Episode URL: ${episode.contentUrl}');

    try {
      await audioPlayerService.playEpisode(episode: episode, resume: true);
      log.info('Started playback from CarPlay: ${episode.title}');
      // Don't auto-navigate to Now Playing - let user use the system Now Playing button
      // which should appear in CarPlay when audio is playing
    } catch (e) {
      log.severe('Failed to play episode from CarPlay: $e');
    }
  }

  // MARK: - Episode Conversion

  /// Rebuilds the PinePods episode behind a CarPlay list item, or null when
  /// the item has no `pinepods_<id>` guid. Built from the item itself (no
  /// network) so it still works offline; the server-download and YouTube flags
  /// are recovered from the stream URL the item was given. playPinepodsEpisode
  /// resolves the up-to-date resume position itself.
  @visibleForTesting
  static PinepodsEpisode? toPinepodsEpisode(Episode episode) {
    if (!episode.guid.startsWith('pinepods_')) return null;
    final episodeId = int.tryParse(episode.guid.replaceFirst('pinepods_', '').split('_').first);
    if (episodeId == null || episodeId == 0) return null;

    final contentUrl = episode.contentUrl ?? '';
    final viaStream = contentUrl.contains('/api/data/stream/');
    final isYoutube = viaStream && contentUrl.contains('type=youtube');

    return PinepodsEpisode(
      podcastName: episode.podcast ?? '',
      episodeTitle: episode.title ?? '',
      episodePubDate: episode.publicationDate?.toIso8601String() ?? '',
      episodeDescription: episode.description ?? '',
      episodeArtwork: episode.imageUrl ?? '',
      episodeUrl: episode.link ?? contentUrl,
      episodeDuration: episode.duration ~/ 1000,
      listenDuration: episode.position ~/ 1000,
      episodeId: episodeId,
      completed: episode.played,
      saved: false,
      queued: false,
      downloaded: viaStream && !isYoutube,
      isYoutube: isYoutube,
      isVideo: episode.isVideo,
    );
  }

  Episode _convertPinepodsEpisode(PinepodsEpisode ep) {
    String contentUrl = ep.episodeUrl;
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      if (ep.downloaded || ep.isYoutube) {
        contentUrl = pinepodsService!.getStreamUrl(
          ep.episodeId,
          settingsService.pinepodsUserId!,
          isYoutube: ep.isYoutube,
          isLocal: ep.downloaded,
        );
      }
    }

    return Episode(
      guid: 'pinepods_${ep.episodeId}',
      pguid: 'pinepods_${ep.podcastId}',
      podcast: ep.podcastName,
      title: ep.episodeTitle,
      description: ep.episodeDescription,
      link: ep.episodeUrl,
      publicationDate: DateTime.tryParse(ep.episodePubDate) ?? DateTime.now(),
      author: '',
      duration: (ep.episodeDuration * 1000).round(),
      contentUrl: contentUrl,
      position: ((ep.listenDuration ?? 0) * 1000).round(),
      imageUrl: serverImageUrl(ep.episodeArtwork),
      played: ep.completed,
      isVideo: ep.isVideo,
      chapters: [],
      chaptersUrl: null,
      persons: [],
      transcriptUrls: [],
    );
  }

  Episode _convertHomeEpisode(HomeEpisode ep) {
    String contentUrl = ep.episodeUrl;
    if (pinepodsService != null && settingsService.pinepodsUserId != null) {
      if (ep.downloaded || ep.isYoutube) {
        contentUrl = pinepodsService!.getStreamUrl(
          ep.episodeId,
          settingsService.pinepodsUserId!,
          isYoutube: ep.isYoutube,
          isLocal: ep.downloaded,
        );
        log.info('Episode "${ep.episodeTitle}" using stream URL (downloaded=${ep.downloaded}, youtube=${ep.isYoutube})');
      } else {
        log.info('Episode "${ep.episodeTitle}" using original URL');
      }
    }

    return Episode(
      guid: 'pinepods_${ep.episodeId}',
      pguid: 'pinepods_${ep.podcastId}',
      podcast: ep.podcastName,
      title: ep.episodeTitle,
      description: ep.episodeDescription,
      link: ep.episodeUrl,
      publicationDate: DateTime.tryParse(ep.episodePubDate) ?? DateTime.now(),
      author: '',
      duration: (ep.episodeDuration * 1000).round(),
      contentUrl: contentUrl,
      position: ((ep.listenDuration ?? 0) * 1000).round(),
      imageUrl: serverImageUrl(ep.episodeArtwork),
      played: ep.completed,
      isVideo: ep.isVideo,
      chapters: [],
      chaptersUrl: null,
      persons: [],
      transcriptUrls: [],
    );
  }

  void dispose() {
    _playbackSubscription?.cancel();
    _refreshRetryTimer?.cancel();
    _flutterCarplay.removeListenerOnConnectionChange();
  }
}
