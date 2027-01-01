// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/bloc/bloc.dart';
import 'package:pinepods_mobile/core/environment.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/search_providers.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:logging/logging.dart';
import 'package:rxdart/rxdart.dart';

class SettingsBloc extends Bloc {
  final log = Logger('SettingsBloc');
  final SettingsService _settingsService;
  final BehaviorSubject<AppSettings> _settings = BehaviorSubject<AppSettings>.seeded(AppSettings.sensibleDefaults());
  final BehaviorSubject<bool> _darkMode = BehaviorSubject<bool>();
  final BehaviorSubject<String> _theme = BehaviorSubject<String>();
  final BehaviorSubject<bool> _markDeletedAsPlayed = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _deleteDownloadedPlayedEpisodes = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _storeDownloadOnSDCard = BehaviorSubject<bool>();
  final BehaviorSubject<double> _playbackSpeed = BehaviorSubject<double>();
  final BehaviorSubject<String> _searchProvider = BehaviorSubject<String>();
  final BehaviorSubject<bool> _externalLinkConsent = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _autoOpenNowPlaying = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _showFunding = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _trimSilence = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _volumeBoost = BehaviorSubject<bool>();
  final BehaviorSubject<int> _fastForwardInterval = BehaviorSubject<int>();
  final BehaviorSubject<int> _rewindInterval = BehaviorSubject<int>();
  final BehaviorSubject<int> _autoUpdatePeriod = BehaviorSubject<int>();
  final BehaviorSubject<int> _layoutMode = BehaviorSubject<int>();
  final BehaviorSubject<String?> _pinepodsServer = BehaviorSubject<String?>();
  final BehaviorSubject<String?> _pinepodsApiKey = BehaviorSubject<String?>();
  final BehaviorSubject<int?> _pinepodsUserId = BehaviorSubject<int?>();
  final BehaviorSubject<String?> _pinepodsUsername = BehaviorSubject<String?>();
  final BehaviorSubject<String?> _pinepodsEmail = BehaviorSubject<String?>();
  final BehaviorSubject<({List<String> order, List<String> hidden})> _bottomBar = BehaviorSubject();
  final BehaviorSubject<String> _topBarShortcut = BehaviorSubject<String>();
  final BehaviorSubject<bool> _autoDownloadWifiOnly = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _preferServerDownloadSource = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _pinepodsUseGravatar = BehaviorSubject<bool>();
  final BehaviorSubject<int> _autoDownloadQueueCount = BehaviorSubject<int>();
  final BehaviorSubject<bool> _mirrorServerDownloads = BehaviorSubject<bool>();
  final BehaviorSubject<int> _deleteDownloadsAfterDays = BehaviorSubject<int>();
  final BehaviorSubject<String> _playButtonStyle = BehaviorSubject<String>();
  final BehaviorSubject<bool> _artworkAccentColors = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _pauseForInterruptions = BehaviorSubject<bool>();
  final BehaviorSubject<bool> _keepSleepTimer = BehaviorSubject<bool>();
  final BehaviorSubject<String> _sleepTimerWindow = BehaviorSubject<String>();
  final BehaviorSubject<bool> _shakeToContinue = BehaviorSubject<bool>();
  final BehaviorSubject<ShakeSensitivity> _shakeSensitivity = BehaviorSubject<ShakeSensitivity>();
  final BehaviorSubject<bool> _turnToContinue = BehaviorSubject<bool>();
  final BehaviorSubject<int> _sleepFadeSeconds = BehaviorSubject<int>();
  final BehaviorSubject<String> _language = BehaviorSubject<String>();
  var _currentSettings = AppSettings.sensibleDefaults();

  final PinepodsService Function() _createService;

  /// [createService] is replaced in tests.
  SettingsBloc(this._settingsService, {PinepodsService Function() createService = PinepodsService.new})
      : _createService = createService {
    _init();
    // Check if we need to fetch user details for existing login
    _fetchUserDetailsIfNeeded();
  }

  /// Refreshes the account details mirrored from the server: username and email when
  /// missing, and the Gravatar setting every start so a change made elsewhere applies.
  Future<void> _fetchUserDetailsIfNeeded() async {
    final userId = _currentSettings.pinepodsUserId;
    if (_currentSettings.pinepodsServer == null || _currentSettings.pinepodsApiKey == null || userId == null) {
      return;
    }

    try {
      final pinepodsService = _createService();
      pinepodsService.setCredentials(_currentSettings.pinepodsServer!, _currentSettings.pinepodsApiKey!);

      final userDetails = await pinepodsService.getUserDetails(userId);
      if (userDetails == null) return;

      if (_currentSettings.pinepodsUsername == null || _currentSettings.pinepodsUsername!.isEmpty) {
        setPinepodsUsername(userDetails['Username'] ?? userDetails['username'] ?? '');
        setPinepodsEmail(userDetails['Email'] ?? userDetails['email'] ?? '');
      }
      setPinepodsUseGravatar(userDetails['UseGravatar'] == true);
    } catch (e) {
      // Silently fail - don't break the app if this fails
      print('Failed to fetch user details on startup: $e');
    }
  }

  void _init() {
    /// Load all settings
    // Add our available search providers.
    var providers = <SearchProvider>[SearchProvider(key: 'itunes', name: 'iTunes')];

    if (podcastIndexKey.isNotEmpty) {
      providers.add(SearchProvider(key: 'podcastindex', name: 'PodcastIndex'));
    }

    _currentSettings = AppSettings(
      theme: ThemeRegistry.normalizeKey(_settingsService.theme),
      markDeletedEpisodesAsPlayed: _settingsService.markDeletedEpisodesAsPlayed,
      deleteDownloadedPlayedEpisodes: _settingsService.deleteDownloadedPlayedEpisodes,
      storeDownloadsSDCard: _settingsService.storeDownloadsSDCard,
      playbackSpeed: _settingsService.playbackSpeed,
      searchProvider: _settingsService.searchProvider,
      searchProviders: providers,
      externalLinkConsent: _settingsService.externalLinkConsent,
      autoOpenNowPlaying: _settingsService.autoOpenNowPlaying,
      showFunding: _settingsService.showFunding,
      autoUpdateEpisodePeriod: _settingsService.autoUpdateEpisodePeriod,
      trimSilence: _settingsService.trimSilence,
      volumeBoost: _settingsService.volumeBoost,
      fastForwardInterval: _settingsService.fastForwardInterval,
      rewindInterval: _settingsService.rewindInterval,
      layout: _settingsService.layoutMode,
      pinepodsServer: _settingsService.pinepodsServer,
      pinepodsApiKey: _settingsService.pinepodsApiKey,
      pinepodsUserId: _settingsService.pinepodsUserId,
      pinepodsUsername: _settingsService.pinepodsUsername,
      pinepodsEmail: _settingsService.pinepodsEmail,
      bottomBarOrder: _settingsService.bottomBarOrder,
      bottomBarHidden: _settingsService.bottomBarHidden,
      topBarShortcut: _settingsService.topBarShortcut,
      autoDownloadWifiOnly: _settingsService.autoDownloadWifiOnly,
      preferServerDownloadSource: _settingsService.preferServerDownloadSource,
      pinepodsUseGravatar: _settingsService.pinepodsUseGravatar,
      autoDownloadQueueCount: _settingsService.autoDownloadQueueCount,
      mirrorServerDownloads: _settingsService.mirrorServerDownloads,
      deleteDownloadsAfterDays: _settingsService.deleteDownloadsAfterDays,
      playButtonStyle: _settingsService.playButtonStyle,
      artworkAccentColors: _settingsService.artworkAccentColors,
      autoPlayQueue: _settingsService.autoPlayQueue,
      pauseForInterruptions: _settingsService.pauseForInterruptions,
      keepSleepTimer: _settingsService.keepSleepTimer,
      sleepTimerWindow: _settingsService.sleepTimerWindow,
      shakeToContinue: _settingsService.shakeToContinue,
      shakeSensitivity: _settingsService.shakeSensitivity,
      turnToContinue: _settingsService.turnToContinue,
      sleepFadeSeconds: _settingsService.sleepFadeSeconds,
      language: _settingsService.language,
      matchSystemTheme: _settingsService.matchSystemTheme,
      lightTheme: _settingsService.lightTheme,
      darkTheme: _settingsService.darkTheme,
    );

    _settings.add(_currentSettings);

    _darkMode.listen((bool darkMode) {
      _currentSettings = _currentSettings.copyWith(theme: darkMode ? 'Dark' : 'Light');
      _settings.add(_currentSettings);
      _settingsService.themeDarkMode = darkMode;
    });

    _theme.listen((String theme) {
      _currentSettings = _currentSettings.copyWith(theme: theme);
      _settings.add(_currentSettings);
      _settingsService.theme = theme;
      
      // Sync with server if authenticated
      _syncThemeToServer(theme);
    });

    _markDeletedAsPlayed.listen((bool mark) {
      _currentSettings = _currentSettings.copyWith(markDeletedEpisodesAsPlayed: mark);
      _settings.add(_currentSettings);
      _settingsService.markDeletedEpisodesAsPlayed = mark;
    });

    _deleteDownloadedPlayedEpisodes.listen((bool delete) {
      _currentSettings = _currentSettings.copyWith(deleteDownloadedPlayedEpisodes: delete);
      _settings.add(_currentSettings);
      _settingsService.deleteDownloadedPlayedEpisodes = delete;
    });

    _storeDownloadOnSDCard.listen((bool sdcard) {
      _currentSettings = _currentSettings.copyWith(storeDownloadsSDCard: sdcard);
      _settings.add(_currentSettings);
      _settingsService.storeDownloadsSDCard = sdcard;
    });

    _playbackSpeed.listen((double speed) {
      _currentSettings = _currentSettings.copyWith(playbackSpeed: speed);
      _settings.add(_currentSettings);
      _settingsService.playbackSpeed = speed;
    });

    _autoOpenNowPlaying.listen((bool autoOpen) {
      _currentSettings = _currentSettings.copyWith(autoOpenNowPlaying: autoOpen);
      _settings.add(_currentSettings);
      _settingsService.autoOpenNowPlaying = autoOpen;
    });

    _showFunding.listen((show) {
      // If the setting has not changed, don't bother updating it
      if (show != _currentSettings.showFunding) {
        _currentSettings = _currentSettings.copyWith(showFunding: show);
        _settingsService.showFunding = show;
      }

      _settings.add(_currentSettings);
    });

    _searchProvider.listen((search) {
      _currentSettings = _currentSettings.copyWith(searchProvider: search);
      _settings.add(_currentSettings);
      _settingsService.searchProvider = search;
    });

    _externalLinkConsent.listen((consent) {
      // If the setting has not changed, don't bother updating it
      if (consent != _settingsService.externalLinkConsent) {
        _currentSettings = _currentSettings.copyWith(externalLinkConsent: consent);
        _settingsService.externalLinkConsent = consent;
      }

      _settings.add(_currentSettings);
    });

    _autoUpdatePeriod.listen((period) {
      _currentSettings = _currentSettings.copyWith(autoUpdateEpisodePeriod: period);
      _settings.add(_currentSettings);
      _settingsService.autoUpdateEpisodePeriod = period;
    });

    _trimSilence.listen((trim) {
      _currentSettings = _currentSettings.copyWith(trimSilence: trim);
      _settings.add(_currentSettings);
      _settingsService.trimSilence = trim;
    });

    _volumeBoost.listen((boost) {
      _currentSettings = _currentSettings.copyWith(volumeBoost: boost);
      _settings.add(_currentSettings);
      _settingsService.volumeBoost = boost;
    });

    _fastForwardInterval.listen((seconds) {
      _currentSettings = _currentSettings.copyWith(fastForwardInterval: seconds);
      _settings.add(_currentSettings);
      _settingsService.fastForwardInterval = seconds;
    });

    _rewindInterval.listen((seconds) {
      _currentSettings = _currentSettings.copyWith(rewindInterval: seconds);
      _settings.add(_currentSettings);
      _settingsService.rewindInterval = seconds;
    });

    _pinepodsServer.listen((server) {
      _currentSettings = _currentSettings.copyWith(pinepodsServer: server);
      _settings.add(_currentSettings);
      _settingsService.pinepodsServer = server;
    });

    _pinepodsApiKey.listen((apiKey) {
      _currentSettings = _currentSettings.copyWith(pinepodsApiKey: apiKey);
      _settings.add(_currentSettings);
      _settingsService.pinepodsApiKey = apiKey;
    });

    _pinepodsUserId.listen((userId) {
      _currentSettings = _currentSettings.copyWith(pinepodsUserId: userId);
      _settings.add(_currentSettings);
      _settingsService.pinepodsUserId = userId;
    });

    _pinepodsUsername.listen((username) {
      _currentSettings = _currentSettings.copyWith(pinepodsUsername: username);
      _settings.add(_currentSettings);
      _settingsService.pinepodsUsername = username;
    });

    _pinepodsEmail.listen((email) {
      _currentSettings = _currentSettings.copyWith(pinepodsEmail: email);
      _settings.add(_currentSettings);
      _settingsService.pinepodsEmail = email;
    });

    _layoutMode.listen((mode) {
      _currentSettings = _currentSettings.copyWith(layout: mode);
      _settings.add(_currentSettings);
      _settingsService.layoutMode = mode;
    });

    _bottomBar.listen((bar) {
      _currentSettings = _currentSettings.copyWith(bottomBarOrder: bar.order, bottomBarHidden: bar.hidden);
      _settings.add(_currentSettings);
      _settingsService.bottomBarOrder = bar.order;
      _settingsService.bottomBarHidden = bar.hidden;
    });

    _topBarShortcut.listen((page) {
      _currentSettings = _currentSettings.copyWith(topBarShortcut: page);
      _settings.add(_currentSettings);
      _settingsService.topBarShortcut = page;
    });

    _autoDownloadWifiOnly.listen((value) {
      _currentSettings = _currentSettings.copyWith(autoDownloadWifiOnly: value);
      _settings.add(_currentSettings);
      _settingsService.autoDownloadWifiOnly = value;
    });

    _preferServerDownloadSource.listen((value) {
      _currentSettings = _currentSettings.copyWith(preferServerDownloadSource: value);
      _settings.add(_currentSettings);
      _settingsService.preferServerDownloadSource = value;
    });

    _pinepodsUseGravatar.listen((value) {
      _currentSettings = _currentSettings.copyWith(pinepodsUseGravatar: value);
      _settings.add(_currentSettings);
      _settingsService.pinepodsUseGravatar = value;
    });

    _autoDownloadQueueCount.listen((value) {
      _currentSettings = _currentSettings.copyWith(autoDownloadQueueCount: value);
      _settings.add(_currentSettings);
      _settingsService.autoDownloadQueueCount = value;
    });

    _mirrorServerDownloads.listen((value) {
      _currentSettings = _currentSettings.copyWith(mirrorServerDownloads: value);
      _settings.add(_currentSettings);
      _settingsService.mirrorServerDownloads = value;
    });

    _deleteDownloadsAfterDays.listen((value) {
      _currentSettings = _currentSettings.copyWith(deleteDownloadsAfterDays: value);
      _settings.add(_currentSettings);
      _settingsService.deleteDownloadsAfterDays = value;
    });

    _playButtonStyle.listen((value) {
      _currentSettings = _currentSettings.copyWith(playButtonStyle: value);
      _settings.add(_currentSettings);
      _settingsService.playButtonStyle = value;
    });

    _artworkAccentColors.listen((value) {
      _currentSettings = _currentSettings.copyWith(artworkAccentColors: value);
      _settings.add(_currentSettings);
      _settingsService.artworkAccentColors = value;
    });

    _pauseForInterruptions.listen((value) {
      _currentSettings = _currentSettings.copyWith(pauseForInterruptions: value);
      _settings.add(_currentSettings);
      _settingsService.pauseForInterruptions = value;
    });

    _keepSleepTimer.listen((value) {
      _currentSettings = _currentSettings.copyWith(keepSleepTimer: value);
      _settings.add(_currentSettings);
      _settingsService.keepSleepTimer = value;
    });

    _shakeToContinue.listen((value) {
      _currentSettings = _currentSettings.copyWith(shakeToContinue: value);
      _settings.add(_currentSettings);
      _settingsService.shakeToContinue = value;
    });

    _shakeSensitivity.listen((value) {
      _currentSettings = _currentSettings.copyWith(shakeSensitivity: value);
      _settings.add(_currentSettings);
      _settingsService.shakeSensitivity = value;
    });

    _turnToContinue.listen((value) {
      _currentSettings = _currentSettings.copyWith(turnToContinue: value);
      _settings.add(_currentSettings);
      _settingsService.turnToContinue = value;
    });

    _sleepFadeSeconds.listen((value) {
      _currentSettings = _currentSettings.copyWith(sleepFadeSeconds: value);
      _settings.add(_currentSettings);
      _settingsService.sleepFadeSeconds = value;
    });

    _sleepTimerWindow.listen((value) {
      _currentSettings = _currentSettings.copyWith(sleepTimerWindow: value);
      _settings.add(_currentSettings);
      _settingsService.sleepTimerWindow = value;
    });

    _language.listen((value) {
      _currentSettings = _currentSettings.copyWith(language: value);
      _settings.add(_currentSettings);
      _settingsService.language = value;
    });
  }

  Stream<AppSettings> get settings => _settings.stream;

  void Function(bool) get darkMode => _darkMode.add;

  void Function(bool) get storeDownloadonSDCard => _storeDownloadOnSDCard.add;

  void Function(bool) get markDeletedAsPlayed => _markDeletedAsPlayed.add;

  void Function(bool) get deleteDownloadedPlayedEpisodes => _deleteDownloadedPlayedEpisodes.add;

  void Function(double) get setPlaybackSpeed => _playbackSpeed.add;

  void Function(bool) get setAutoOpenNowPlaying => _autoOpenNowPlaying.add;

  void Function(String) get setSearchProvider => _searchProvider.add;

  void Function(bool) get setExternalLinkConsent => _externalLinkConsent.add;

  void Function(bool) get setShowFunding => _showFunding.add;

  void Function(int) get autoUpdatePeriod => _autoUpdatePeriod.add;

  void Function(bool) get trimSilence => _trimSilence.add;

  void Function(bool) get volumeBoost => _volumeBoost.add;

  void Function(int) get setFastForwardInterval => _fastForwardInterval.add;

  void Function(int) get setRewindInterval => _rewindInterval.add;

  void Function(int) get layoutMode => _layoutMode.add;

  void Function(String?) get setPinepodsServer => _pinepodsServer.add;

  void Function(String?) get setPinepodsApiKey => _pinepodsApiKey.add;

  void Function(int?) get setPinepodsUserId => _pinepodsUserId.add;

  void Function(String?) get setPinepodsUsername => _pinepodsUsername.add;

  void Function(String?) get setPinepodsEmail => _pinepodsEmail.add;

  /// Every page in its order, and which of them don't show.
  void setBottomBar(List<String> order, List<String> hidden) => _bottomBar.add((order: order, hidden: hidden));

  void Function(String) get setTopBarShortcut => _topBarShortcut.add;

  void Function(bool) get setAutoDownloadWifiOnly => _autoDownloadWifiOnly.add;

  void Function(bool) get setPreferServerDownloadSource => _preferServerDownloadSource.add;

  void Function(bool) get setPinepodsUseGravatar => _pinepodsUseGravatar.add;

  void Function(int) get setAutoDownloadQueueCount => _autoDownloadQueueCount.add;

  void Function(bool) get setMirrorServerDownloads => _mirrorServerDownloads.add;

  void Function(int) get setDeleteDownloadsAfterDays => _deleteDownloadsAfterDays.add;

  void Function(String) get setPlayButtonStyle => _playButtonStyle.add;

  void Function(bool) get setArtworkAccentColors => _artworkAccentColors.add;

  void Function(bool) get setPauseForInterruptions => _pauseForInterruptions.add;

  void Function(bool) get setKeepSleepTimer => _keepSleepTimer.add;

  void Function(String) get setSleepTimerWindow => _sleepTimerWindow.add;

  void Function(bool) get setShakeToContinue => _shakeToContinue.add;

  void Function(ShakeSensitivity) get setShakeSensitivity => _shakeSensitivity.add;

  void Function(bool) get setTurnToContinue => _turnToContinue.add;

  void Function(int) get setSleepFadeSeconds => _sleepFadeSeconds.add;

  void Function(String) get setLanguage => _language.add;

  void Function(String) get setTheme => _theme.add;

  AppSettings get currentSettings => _settings.value;

  /// Follow the device's light/dark mode, or go back to the one fixed theme.
  void setMatchSystemTheme(bool value) {
    // Settle both themes when turning it on, so every device shows the same two.
    final light = value && _currentSettings.lightTheme == null ? ThemeRegistry.lightKey(_currentSettings) : null;
    final dark = value && _currentSettings.darkTheme == null ? ThemeRegistry.darkKey(_currentSettings) : null;
    _updateThemeSettings(matchSystem: value, lightTheme: light, darkTheme: dark);
  }

  void setLightTheme(String theme) => _updateThemeSettings(lightTheme: theme);

  void setDarkTheme(String theme) => _updateThemeSettings(darkTheme: theme);

  void _updateThemeSettings({bool? matchSystem, String? lightTheme, String? darkTheme}) {
    _currentSettings = _currentSettings.copyWith(
      matchSystemTheme: matchSystem,
      lightTheme: lightTheme,
      darkTheme: darkTheme,
    );
    _settings.add(_currentSettings);
    if (matchSystem != null) _settingsService.matchSystemTheme = matchSystem;
    if (lightTheme != null) _settingsService.lightTheme = lightTheme;
    if (darkTheme != null) _settingsService.darkTheme = darkTheme;

    _sendTheme((service, userId) => service.updateThemeSettings(
          userId,
          matchSystem: matchSystem,
          lightTheme: lightTheme,
          darkTheme: darkTheme,
        ));
  }

  Future<void> _syncThemeToServer(String theme) =>
      _sendTheme((service, userId) => service.setUserTheme(userId, theme));

  Future<void> _sendTheme(Future<bool> Function(PinepodsService service, int userId) send) async {
    try {
      // Only sync if we have PinePods credentials
      final account = _account();
      if (account == null) return;

      if (await send(account.api, account.userId)) {
        log.info('Theme synced to server');
      } else {
        log.warning('The server did not store the theme');
      }
    } catch (e) {
      log.warning('Failed to sync theme to server: $e');
      // Don't throw - theme should still work locally
    }
  }

  Future<void> fetchThemeFromServer() async {
    try {
      // Only fetch if we have PinePods credentials
      if (_currentSettings.pinepodsServer != null &&
          _currentSettings.pinepodsApiKey != null &&
          _currentSettings.pinepodsUserId != null) {
        
        final pinepodsService = _createService();
        pinepodsService.setCredentials(
          _currentSettings.pinepodsServer!,
          _currentSettings.pinepodsApiKey!,
        );
        
        final found = await pinepodsService.getThemeSettings(_currentSettings.pinepodsUserId!);
        if (found != null) applyServerTheme(found);
      }
    } catch (e) {
      log.warning('Failed to fetch theme from server: $e');
      // Don't throw - continue with local theme
    }
  }

  void _applyAutoPlayQueue(bool value) {
    if (value == _currentSettings.autoPlayQueue) return;
    _currentSettings = _currentSettings.copyWith(autoPlayQueue: value);
    _settings.add(_currentSettings);
    _settingsService.autoPlayQueue = value;
  }

  /// A service for the signed-in account, or null when signed out.
  ({PinepodsService api, int userId})? _account() {
    final server = _currentSettings.pinepodsServer;
    final apiKey = _currentSettings.pinepodsApiKey;
    final userId = _currentSettings.pinepodsUserId;
    if (server == null || apiKey == null || userId == null) return null;
    return (api: _createService()..setCredentials(server, apiKey), userId: userId);
  }

  // A read that started before the user's latest change must not undo it.
  int _autoPlayQueueChanges = 0;

  /// Take over the account's "play the queue automatically" setting, which may have been
  /// changed in another app. Keeps the device's value when the server can't be asked.
  Future<void> syncAutoPlayQueue() async {
    final account = _account();
    if (account == null) return;
    final changes = _autoPlayQueueChanges;
    try {
      final enabled = await account.api.getAutoPlayQueue(account.userId).timeout(const Duration(seconds: 5));
      if (enabled == null || changes != _autoPlayQueueChanges) return;
      // Turned off on this device before the server kept the setting: tell the server.
      if (!_settingsService.autoPlayQueueSynced && enabled && !_currentSettings.autoPlayQueue) {
        await account.api.setAutoPlayQueue(account.userId, false);
      } else {
        _applyAutoPlayQueue(enabled);
      }
      _settingsService.autoPlayQueueSynced = true;
    } catch (e) {
      log.fine('Could not read queue auto-play from the server: $e');
    }
  }

  /// Change "play the queue automatically" for the account. Returns false, with nothing
  /// changed, when the server couldn't save it.
  Future<bool> setAutoPlayQueue(bool enabled) async {
    _autoPlayQueueChanges++;
    final previous = _currentSettings.autoPlayQueue;
    _applyAutoPlayQueue(enabled);
    final account = _account();
    if (account == null) return true;
    try {
      // An older server doesn't have the setting; it then applies to this device.
      if (await account.api.setAutoPlayQueue(account.userId, enabled)) {
        _settingsService.autoPlayQueueSynced = true;
      }
      return true;
    } catch (e) {
      log.warning('Could not save queue auto-play: $e');
      _applyAutoPlayQueue(previous);
      return false;
    }
  }

  /// Take over the account's theme choice without sending it back.
  @visibleForTesting
  void applyServerTheme(ServerThemeSettings found) {
    final serverTheme = found.theme;
    if (serverTheme != null && serverTheme.isNotEmpty) {
      final theme = ThemeRegistry.normalizeKey(serverTheme);
      _settingsService.theme = theme;
      _currentSettings = _currentSettings.copyWith(theme: theme);
    }
    // Servers that only know one theme leave this device's own choice in place.
    final matchSystem = found.matchSystem;
    if (matchSystem != null) {
      _settingsService.matchSystemTheme = matchSystem;
      if (found.lightTheme != null) _settingsService.lightTheme = found.lightTheme;
      if (found.darkTheme != null) _settingsService.darkTheme = found.darkTheme;
      _currentSettings = _currentSettings.copyWith(
        matchSystemTheme: matchSystem,
        lightTheme: found.lightTheme,
        darkTheme: found.darkTheme,
      );
    }
    _settings.add(_currentSettings);
    log.info('Theme fetched from server: $serverTheme');
  }

  @override
  void dispose() {
    _darkMode.close();
    _theme.close();
    _markDeletedAsPlayed.close();
    _deleteDownloadedPlayedEpisodes.close();
    _storeDownloadOnSDCard.close();
    _playbackSpeed.close();
    _searchProvider.close();
    _externalLinkConsent.close();
    _autoOpenNowPlaying.close();
    _showFunding.close();
    _trimSilence.close();
    _volumeBoost.close();
    _fastForwardInterval.close();
    _rewindInterval.close();
    _autoUpdatePeriod.close();
    _layoutMode.close();
    _pinepodsServer.close();
    _pinepodsApiKey.close();
    _pinepodsUserId.close();
    _pinepodsUsername.close();
    _pinepodsEmail.close();
    _bottomBar.close();
    _topBarShortcut.close();
    _autoDownloadWifiOnly.close();
    _preferServerDownloadSource.close();
    _pinepodsUseGravatar.close();
    _autoDownloadQueueCount.close();
    _mirrorServerDownloads.close();
    _deleteDownloadsAfterDays.close();
    _playButtonStyle.close();
    _artworkAccentColors.close();
    _pauseForInterruptions.close();
    _keepSleepTimer.close();
    _sleepTimerWindow.close();
    _shakeToContinue.close();
    _shakeSensitivity.close();
    _turnToContinue.close();
    _sleepFadeSeconds.close();
    _language.close();
    _settings.close();
  }
}
