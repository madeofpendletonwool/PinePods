// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/entities/search_providers.dart';
import 'package:pinepods_mobile/entities/sleep.dart';

/// Every page the bottom bar can have, in the default order.
/// These are page ids, not display text; see bottomNavLabel.
const List<String> defaultBottomBarOrder = [
  'Home', 'Feed', 'Inbox', 'Queue', 'Saved', 'Podcasts', 'People', 'Downloads', 'History', 'Playlists', 'Search', // i18n-ignore
];

/// A saved bar order made usable: pages it doesn't know are dropped, and pages
/// added since it was saved are appended, so updates don't hide new tabs.
List<String> normalizeBottomBarOrder(List<String> saved) {
  final known = saved.where(defaultBottomBarOrder.contains).toSet().toList();
  return [...known, ...defaultBottomBarOrder.where((p) => !known.contains(p))];
}

/// Pages that aren't in the bottom bar until they're turned on.
const List<String> defaultBottomBarHidden = ['Queue']; // i18n-ignore

/// The page the top bar's button opens unless another one is chosen.
const String defaultTopBarShortcut = 'Queue'; // i18n-ignore

class AppSettings {
  /// The current theme name.
  final String theme;

  /// True if episodes are marked as played when deleted.
  final bool markDeletedEpisodesAsPlayed;

  /// True if downloaded played episodes must be deleted automatically.
  final bool deleteDownloadedPlayedEpisodes;

  /// True if downloads should be saved to the SD card.
  final bool storeDownloadsSDCard;

  /// The default playback speed.
  final double playbackSpeed;

  /// The search provider: itunes or podcastindex.
  final String? searchProvider;

  /// List of search providers: currently itunes or podcastindex.
  final List<SearchProvider> searchProviders;

  /// True if the user has confirmed dialog accepting funding links.
  final bool externalLinkConsent;

  /// If true the main player window will open as soon as an episode starts.
  final bool autoOpenNowPlaying;

  /// If true the funding link icon will appear (if the podcast supports it).
  final bool showFunding;

  /// If -1 never; 0 always; otherwise time in minutes.
  final int autoUpdateEpisodePeriod;

  /// If true, silence in audio playback is trimmed. Currently Android only.
  final bool trimSilence;

  /// If true, volume is boosted. Currently Android only.
  final bool volumeBoost;

  /// Number of seconds the fast-forward control skips ahead.
  final int fastForwardInterval;

  /// Number of seconds the rewind control skips back.
  final int rewindInterval;

  /// If 0, list view; else grid view
  final int layout;

  final String? pinepodsServer;

  final String? pinepodsApiKey;

  final int? pinepodsUserId;

  final String? pinepodsUsername;

  final String? pinepodsEmail;

  /// Custom order for bottom navigation bar items, hidden ones included.
  final List<String> bottomBarOrder;

  /// The pages of [bottomBarOrder] that don't show.
  final List<String> bottomBarHidden;

  /// The page the top bar's button opens.
  final String topBarShortcut;

  /// The pages in the bottom bar. A tab's index is its position here.
  List<String> get bottomBarPages {
    final pages = bottomBarOrder.where((p) => !bottomBarHidden.contains(p)).toList();
    return pages.isEmpty ? [bottomBarOrder.first] : pages;
  }

  /// Only run automatic downloads while connected to WiFi/ethernet.
  final bool autoDownloadWifiOnly;

  /// Prefer pulling episode bytes from the server's downloaded copy when one
  /// exists, falling back to the original feed URL otherwise.
  final bool preferServerDownloadSource;

  /// Whether to show the user's Gravatar. Mirrors the server setting; off by default.
  final bool pinepodsUseGravatar;

  /// Number of leading queue episodes to keep downloaded locally (0 = disabled).
  final int autoDownloadQueueCount;

  /// Keep local downloads mirrored to the server's downloaded episodes.
  final bool mirrorServerDownloads;

  /// Remove device downloads older than this many days (0 = never).
  final int deleteDownloadsAfterDays;

  /// Episode card play button style: ring, outline, bare or tinted.
  final String playButtonStyle;

  /// Tint episode cards with a colour pulled from the podcast artwork.
  final bool artworkAccentColors;

  /// When an episode ends, start the next one in the queue.
  final bool autoPlayQueue;

  /// Android: pause, rather than lower the volume, for another app's short sounds.
  final bool pauseForInterruptions;

  /// Start the last sleep timer again whenever playback starts.
  final bool keepSleepTimer;

  /// Time of day [keepSleepTimer] applies in, "fromMinutes-toMinutes"; empty
  /// for any time.
  final String sleepTimerWindow;

  /// Android: a shake as the sleep timer ends, or just after, continues playback.
  final bool shakeToContinue;
  final ShakeSensitivity shakeSensitivity;

  /// With [shakeToContinue], turning the phone over does the same.
  final bool turnToContinue;

  /// How long a timed sleep fades the volume out before it pauses.
  final int sleepFadeSeconds;

  /// UI language code (e.g. en, pt-BR, zh-Hans); empty follows the device.
  final String language;

  /// Follow the device's light/dark mode with [lightTheme] and [darkTheme]
  /// instead of showing [theme].
  final bool matchSystemTheme;

  /// Theme names as stored on the server; null until chosen.
  final String? lightTheme;
  final String? darkTheme;

  AppSettings({
    required this.theme,
    required this.markDeletedEpisodesAsPlayed,
    required this.deleteDownloadedPlayedEpisodes,
    required this.storeDownloadsSDCard,
    required this.playbackSpeed,
    required this.searchProvider,
    required this.searchProviders,
    required this.externalLinkConsent,
    required this.autoOpenNowPlaying,
    required this.showFunding,
    required this.autoUpdateEpisodePeriod,
    required this.trimSilence,
    required this.volumeBoost,
    required this.fastForwardInterval,
    required this.rewindInterval,
    required this.layout,
    this.pinepodsServer,
    this.pinepodsApiKey,
    this.pinepodsUserId,
    this.pinepodsUsername,
    this.pinepodsEmail,
    required this.bottomBarOrder,
    this.bottomBarHidden = defaultBottomBarHidden,
    this.topBarShortcut = defaultTopBarShortcut,
    this.autoDownloadWifiOnly = true,
    this.preferServerDownloadSource = true,
    this.pinepodsUseGravatar = false,
    this.autoDownloadQueueCount = 0,
    this.mirrorServerDownloads = false,
    this.deleteDownloadsAfterDays = 0,
    this.playButtonStyle = 'ring',
    this.artworkAccentColors = true,
    this.autoPlayQueue = true,
    this.pauseForInterruptions = true,
    this.keepSleepTimer = false,
    this.sleepTimerWindow = '',
    this.shakeToContinue = false,
    this.shakeSensitivity = ShakeSensitivity.medium,
    this.turnToContinue = false,
    this.sleepFadeSeconds = defaultSleepFadeSeconds,
    this.language = '',
    this.matchSystemTheme = false,
    this.lightTheme,
    this.darkTheme,
  });

  AppSettings.sensibleDefaults()
      : theme = 'Dark', // i18n-ignore
        markDeletedEpisodesAsPlayed = false,
        deleteDownloadedPlayedEpisodes = false,
        storeDownloadsSDCard = false,
        playbackSpeed = 1.0,
        searchProvider = 'itunes',
        searchProviders = <SearchProvider>[],
        externalLinkConsent = false,
        autoOpenNowPlaying = false,
        showFunding = true,
        autoUpdateEpisodePeriod = -1,
        trimSilence = false,
        volumeBoost = false,
        fastForwardInterval = 30,
        rewindInterval = 10,
        layout = 0,
        pinepodsServer = null,
        pinepodsApiKey = null,
        pinepodsUserId = null,
        pinepodsUsername = null,
        pinepodsEmail = null,
        bottomBarOrder = defaultBottomBarOrder,
        bottomBarHidden = defaultBottomBarHidden,
        topBarShortcut = defaultTopBarShortcut,
        autoDownloadWifiOnly = true,
        preferServerDownloadSource = true,
        pinepodsUseGravatar = false,
        autoDownloadQueueCount = 0,
        mirrorServerDownloads = false,
        deleteDownloadsAfterDays = 0,
        playButtonStyle = 'ring',
        artworkAccentColors = true,
        autoPlayQueue = true,
        pauseForInterruptions = true,
        keepSleepTimer = false,
        sleepTimerWindow = '',
        shakeToContinue = false,
        shakeSensitivity = ShakeSensitivity.medium,
        turnToContinue = false,
        sleepFadeSeconds = defaultSleepFadeSeconds,
        language = '',
        matchSystemTheme = false,
        lightTheme = null,
        darkTheme = null;

  AppSettings copyWith({
    String? theme,
    bool? markDeletedEpisodesAsPlayed,
    bool? deleteDownloadedPlayedEpisodes,
    bool? storeDownloadsSDCard,
    double? playbackSpeed,
    String? searchProvider,
    List<SearchProvider>? searchProviders,
    bool? externalLinkConsent,
    bool? autoOpenNowPlaying,
    bool? showFunding,
    int? autoUpdateEpisodePeriod,
    bool? trimSilence,
    bool? volumeBoost,
    int? fastForwardInterval,
    int? rewindInterval,
    int? layout,
    String? pinepodsServer,
    String? pinepodsApiKey,
    int? pinepodsUserId,
    String? pinepodsUsername,
    String? pinepodsEmail,
    List<String>? bottomBarOrder,
    List<String>? bottomBarHidden,
    String? topBarShortcut,
    bool? autoDownloadWifiOnly,
    bool? preferServerDownloadSource,
    bool? pinepodsUseGravatar,
    int? autoDownloadQueueCount,
    bool? mirrorServerDownloads,
    int? deleteDownloadsAfterDays,
    String? playButtonStyle,
    bool? artworkAccentColors,
    bool? autoPlayQueue,
    bool? pauseForInterruptions,
    bool? keepSleepTimer,
    String? sleepTimerWindow,
    bool? shakeToContinue,
    ShakeSensitivity? shakeSensitivity,
    bool? turnToContinue,
    int? sleepFadeSeconds,
    String? language,
    bool? matchSystemTheme,
    String? lightTheme,
    String? darkTheme,
  }) =>
      AppSettings(
        theme: theme ?? this.theme,
        markDeletedEpisodesAsPlayed: markDeletedEpisodesAsPlayed ?? this.markDeletedEpisodesAsPlayed,
        deleteDownloadedPlayedEpisodes: deleteDownloadedPlayedEpisodes ?? this.deleteDownloadedPlayedEpisodes,
        storeDownloadsSDCard: storeDownloadsSDCard ?? this.storeDownloadsSDCard,
        playbackSpeed: playbackSpeed ?? this.playbackSpeed,
        searchProvider: searchProvider ?? this.searchProvider,
        searchProviders: searchProviders ?? this.searchProviders,
        externalLinkConsent: externalLinkConsent ?? this.externalLinkConsent,
        autoOpenNowPlaying: autoOpenNowPlaying ?? this.autoOpenNowPlaying,
        showFunding: showFunding ?? this.showFunding,
        autoUpdateEpisodePeriod: autoUpdateEpisodePeriod ?? this.autoUpdateEpisodePeriod,
        trimSilence: trimSilence ?? this.trimSilence,
        volumeBoost: volumeBoost ?? this.volumeBoost,
        fastForwardInterval: fastForwardInterval ?? this.fastForwardInterval,
        rewindInterval: rewindInterval ?? this.rewindInterval,
        layout: layout ?? this.layout,
        pinepodsServer: pinepodsServer ?? this.pinepodsServer,
        pinepodsApiKey: pinepodsApiKey ?? this.pinepodsApiKey,
        pinepodsUserId: pinepodsUserId ?? this.pinepodsUserId,
        pinepodsUsername: pinepodsUsername ?? this.pinepodsUsername,
        pinepodsEmail: pinepodsEmail ?? this.pinepodsEmail,
        bottomBarOrder: bottomBarOrder ?? this.bottomBarOrder,
        bottomBarHidden: bottomBarHidden ?? this.bottomBarHidden,
        topBarShortcut: topBarShortcut ?? this.topBarShortcut,
        autoDownloadWifiOnly: autoDownloadWifiOnly ?? this.autoDownloadWifiOnly,
        preferServerDownloadSource: preferServerDownloadSource ?? this.preferServerDownloadSource,
        pinepodsUseGravatar: pinepodsUseGravatar ?? this.pinepodsUseGravatar,
        autoDownloadQueueCount: autoDownloadQueueCount ?? this.autoDownloadQueueCount,
        mirrorServerDownloads: mirrorServerDownloads ?? this.mirrorServerDownloads,
        deleteDownloadsAfterDays: deleteDownloadsAfterDays ?? this.deleteDownloadsAfterDays,
        playButtonStyle: playButtonStyle ?? this.playButtonStyle,
        artworkAccentColors: artworkAccentColors ?? this.artworkAccentColors,
        autoPlayQueue: autoPlayQueue ?? this.autoPlayQueue,
        pauseForInterruptions: pauseForInterruptions ?? this.pauseForInterruptions,
        keepSleepTimer: keepSleepTimer ?? this.keepSleepTimer,
        sleepTimerWindow: sleepTimerWindow ?? this.sleepTimerWindow,
        shakeToContinue: shakeToContinue ?? this.shakeToContinue,
        shakeSensitivity: shakeSensitivity ?? this.shakeSensitivity,
        turnToContinue: turnToContinue ?? this.turnToContinue,
        sleepFadeSeconds: sleepFadeSeconds ?? this.sleepFadeSeconds,
        language: language ?? this.language,
        matchSystemTheme: matchSystemTheme ?? this.matchSystemTheme,
        lightTheme: lightTheme ?? this.lightTheme,
        darkTheme: darkTheme ?? this.darkTheme,
      );
}
