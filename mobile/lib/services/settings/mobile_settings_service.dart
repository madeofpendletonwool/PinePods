// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'dart:math';

import 'package:pinepods_mobile/core/environment.dart';
import 'package:pinepods_mobile/core/extensions.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';
import 'package:rxdart/rxdart.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// An implementation [SettingsService] for mobile devices backed by
/// shared preferences.
class MobileSettingsService extends SettingsService {
  static late SharedPreferences _sharedPreferences;
  static MobileSettingsService? _instance;

  final settingsNotifier = PublishSubject<String>();

  MobileSettingsService._create();

  static Future<MobileSettingsService?> instance() async {
    if (_instance == null) {
      _instance = MobileSettingsService._create();

      _sharedPreferences = await SharedPreferences.getInstance();
      HttpsUpgrade.setServer(_sharedPreferences.getString('pinepods_server'));
      await ServerConnection.instance.start(_sharedPreferences);
    }

    return _instance;
  }

  @override
  bool get markDeletedEpisodesAsPlayed => _sharedPreferences.getBool('markplayedasdeleted') ?? false;

  @override
  set markDeletedEpisodesAsPlayed(bool value) {
    _sharedPreferences.setBool('markplayedasdeleted', value);
    settingsNotifier.sink.add('markplayedasdeleted');
  }

  @override
  String? get pinepodsServer => _sharedPreferences.getString('pinepods_server');

  @override
  set pinepodsServer(String? value) {
    if (value == null) {
      _sharedPreferences.remove('pinepods_server');
    } else {
      _sharedPreferences.setString('pinepods_server', value);
    }
    HttpsUpgrade.setServer(value);
    ServerConnection.instance.setServer(value);
    settingsNotifier.sink.add('pinepods_server');
  }

  @override
  String? get pinepodsApiKey => _sharedPreferences.getString('pinepods_api_key');

  @override
  set pinepodsApiKey(String? value) {
    if (value == null) {
      _sharedPreferences.remove('pinepods_api_key');
    } else {
      _sharedPreferences.setString('pinepods_api_key', value);
    }
    settingsNotifier.sink.add('pinepods_api_key');
  }

  @override
  int? get pinepodsUserId => _sharedPreferences.getInt('pinepods_user_id');

  @override
  set pinepodsUserId(int? value) {
    if (value == null) {
      _sharedPreferences.remove('pinepods_user_id');
    } else {
      _sharedPreferences.setInt('pinepods_user_id', value);
    }
    settingsNotifier.sink.add('pinepods_user_id');
  }

  @override
  String? get pinepodsUsername => _sharedPreferences.getString('pinepods_username');

  @override
  set pinepodsUsername(String? value) {
    if (value == null) {
      _sharedPreferences.remove('pinepods_username');
    } else {
      _sharedPreferences.setString('pinepods_username', value);
    }
    settingsNotifier.sink.add('pinepods_username');
  }

  @override
  String? get pinepodsEmail => _sharedPreferences.getString('pinepods_email');

  @override
  set pinepodsEmail(String? value) {
    if (value == null) {
      _sharedPreferences.remove('pinepods_email');
    } else {
      _sharedPreferences.setString('pinepods_email', value);
    }
    settingsNotifier.sink.add('pinepods_email');
  }

  @override
  bool get deleteDownloadedPlayedEpisodes => _sharedPreferences.getBool('deleteDownloadedPlayedEpisodes') ?? false;

  @override
  set deleteDownloadedPlayedEpisodes(bool value) {
    _sharedPreferences.setBool('deleteDownloadedPlayedEpisodes', value);
    settingsNotifier.sink.add('deleteDownloadedPlayedEpisodes');
  }

  @override
  bool get storeDownloadsSDCard => _sharedPreferences.getBool('savesdcard') ?? false;

  @override
  set storeDownloadsSDCard(bool value) {
    _sharedPreferences.setBool('savesdcard', value);
    settingsNotifier.sink.add('savesdcard');
  }

  @override
  bool get themeDarkMode {
    var theme = _sharedPreferences.getString('theme') ?? 'Dark';

    return theme == 'Dark';
  }

  @override
  set themeDarkMode(bool value) {
    _sharedPreferences.setString('theme', value ? 'Dark' : 'Light');
    settingsNotifier.sink.add('theme');
  }

  String get theme {
    return _sharedPreferences.getString('theme') ?? 'Dark';
  }

  set theme(String value) {
    _sharedPreferences.setString('theme', value);
    settingsNotifier.sink.add('theme');
  }

  @override
  bool get matchSystemTheme => _sharedPreferences.getBool('match_system_theme') ?? false;

  @override
  set matchSystemTheme(bool value) {
    _sharedPreferences.setBool('match_system_theme', value);
    settingsNotifier.sink.add('match_system_theme');
  }

  @override
  String? get lightTheme => _sharedPreferences.getString('light_theme');

  @override
  set lightTheme(String? value) => _setThemeName('light_theme', value);

  @override
  String? get darkTheme => _sharedPreferences.getString('dark_theme');

  @override
  set darkTheme(String? value) => _setThemeName('dark_theme', value);

  void _setThemeName(String key, String? value) {
    if (value == null) {
      _sharedPreferences.remove(key);
    } else {
      _sharedPreferences.setString(key, value);
    }
    settingsNotifier.sink.add(key);
  }

  @override
  set playbackSpeed(double playbackSpeed) {
    _sharedPreferences.setDouble('speed', playbackSpeed);
    settingsNotifier.sink.add('speed');
  }

  @override
  double get playbackSpeed {
    var speed = _sharedPreferences.getDouble('speed') ?? 1.0;

    // We used to use 0.25 increments and now we use 0.1. Round
    // any setting that uses the old 0.25.
    var mod = pow(10.0, 1).toDouble();
    return ((speed * mod).round().toDouble() / mod);
  }

  @override
  set searchProvider(String provider) {
    _sharedPreferences.setString('search', provider);
    settingsNotifier.sink.add('search');
  }

  @override
  String get searchProvider {
    // If we do not have PodcastIndex key, fallback to iTunes
    if (podcastIndexKey.isEmpty) {
      return 'itunes';
    } else {
      return _sharedPreferences.getString('search') ?? 'itunes';
    }
  }

  @override
  set externalLinkConsent(bool consent) {
    _sharedPreferences.setBool('elconsent', consent);
    settingsNotifier.sink.add('elconsent');
  }

  @override
  bool get externalLinkConsent {
    return _sharedPreferences.getBool('elconsent') ?? false;
  }

  @override
  set autoOpenNowPlaying(bool autoOpenNowPlaying) {
    _sharedPreferences.setBool('autoopennowplaying', autoOpenNowPlaying);
    settingsNotifier.sink.add('autoopennowplaying');
  }

  @override
  bool get autoOpenNowPlaying {
    return _sharedPreferences.getBool('autoopennowplaying') ?? false;
  }

  @override
  set showFunding(bool show) {
    _sharedPreferences.setBool('showFunding', show);
    settingsNotifier.sink.add('showFunding');
  }

  @override
  bool get showFunding {
    return _sharedPreferences.getBool('showFunding') ?? true;
  }

  @override
  set autoUpdateEpisodePeriod(int period) {
    _sharedPreferences.setInt('autoUpdateEpisodePeriod', period);
    settingsNotifier.sink.add('autoUpdateEpisodePeriod');
  }

  @override
  int get autoUpdateEpisodePeriod {
    /// Default to 3 hours.
    return _sharedPreferences.getInt('autoUpdateEpisodePeriod') ?? 180;
  }

  @override
  set trimSilence(bool trim) {
    _sharedPreferences.setBool('trimSilence', trim);
    settingsNotifier.sink.add('trimSilence');
  }

  @override
  bool get trimSilence {
    return _sharedPreferences.getBool('trimSilence') ?? false;
  }

  @override
  set volumeBoost(bool boost) {
    _sharedPreferences.setBool('volumeBoost', boost);
    settingsNotifier.sink.add('volumeBoost');
  }

  @override
  bool get volumeBoost {
    return _sharedPreferences.getBool('volumeBoost') ?? false;
  }

  @override
  set fastForwardInterval(int seconds) {
    _sharedPreferences.setInt('fastForwardInterval', seconds);
    settingsNotifier.sink.add('fastForwardInterval');
  }

  @override
  int get fastForwardInterval {
    return _sharedPreferences.getInt('fastForwardInterval') ?? 30;
  }

  @override
  set rewindInterval(int seconds) {
    _sharedPreferences.setInt('rewindInterval', seconds);
    settingsNotifier.sink.add('rewindInterval');
  }

  @override
  int get rewindInterval {
    return _sharedPreferences.getInt('rewindInterval') ?? 10;
  }

  @override
  set layoutMode(int mode) {
    _sharedPreferences.setInt('layout', mode);
    settingsNotifier.sink.add('layout');
  }

  @override
  int get layoutMode {
    return _sharedPreferences.getInt('layout') ?? 0;
  }

  @override
  List<String> get bottomBarOrder {
    final orderString = _sharedPreferences.getString('bottom_bar_order');
    if (orderString != null) {
      return normalizeBottomBarOrder(orderString.split(','));
    }
    return defaultBottomBarOrder;
  }

  @override
  set bottomBarOrder(List<String> value) {
    _sharedPreferences.setString('bottom_bar_order', value.join(','));
    settingsNotifier.sink.add('bottom_bar_order');
  }

  @override
  List<String> get bottomBarHidden =>
      _sharedPreferences.getStringList('bottom_bar_hidden') ?? defaultBottomBarHidden;

  @override
  set bottomBarHidden(List<String> value) {
    _sharedPreferences.setStringList('bottom_bar_hidden', value);
    settingsNotifier.sink.add('bottom_bar_hidden');
  }

  @override
  String get topBarShortcut => _sharedPreferences.getString('top_bar_shortcut') ?? defaultTopBarShortcut;

  @override
  set topBarShortcut(String value) {
    _sharedPreferences.setString('top_bar_shortcut', value);
    settingsNotifier.sink.add('top_bar_shortcut');
  }

  @override
  bool get autoDownloadWifiOnly => _sharedPreferences.getBool('autoDownloadWifiOnly') ?? true;

  @override
  set autoDownloadWifiOnly(bool value) {
    _sharedPreferences.setBool('autoDownloadWifiOnly', value);
    settingsNotifier.sink.add('autoDownloadWifiOnly');
  }

  @override
  bool get preferServerDownloadSource => _sharedPreferences.getBool('preferServerDownloadSource') ?? true;

  @override
  set preferServerDownloadSource(bool value) {
    _sharedPreferences.setBool('preferServerDownloadSource', value);
    settingsNotifier.sink.add('preferServerDownloadSource');
  }

  @override
  bool get pinepodsUseGravatar => _sharedPreferences.getBool('pinepods_use_gravatar') ?? false;

  @override
  set pinepodsUseGravatar(bool value) {
    _sharedPreferences.setBool('pinepods_use_gravatar', value);
    settingsNotifier.sink.add('pinepods_use_gravatar');
  }

  @override
  int get autoDownloadQueueCount => _sharedPreferences.getInt('autoDownloadQueueCount') ?? 0;

  @override
  set autoDownloadQueueCount(int value) {
    _sharedPreferences.setInt('autoDownloadQueueCount', value);
    settingsNotifier.sink.add('autoDownloadQueueCount');
  }

  @override
  bool get mirrorServerDownloads => _sharedPreferences.getBool('mirrorServerDownloads') ?? false;

  @override
  set mirrorServerDownloads(bool value) {
    _sharedPreferences.setBool('mirrorServerDownloads', value);
    settingsNotifier.sink.add('mirrorServerDownloads');
  }

  @override
  int get deleteDownloadsAfterDays => _sharedPreferences.getInt('deleteDownloadsAfterDays') ?? 0;

  @override
  set deleteDownloadsAfterDays(int value) {
    _sharedPreferences.setInt('deleteDownloadsAfterDays', value);
    settingsNotifier.sink.add('deleteDownloadsAfterDays');
  }

  @override
  String get playButtonStyle => _sharedPreferences.getString('playButtonStyle') ?? 'ring';

  @override
  set playButtonStyle(String value) {
    _sharedPreferences.setString('playButtonStyle', value);
    settingsNotifier.sink.add('playButtonStyle');
  }

  @override
  bool get artworkAccentColors => _sharedPreferences.getBool('artworkAccentColors') ?? true;

  @override
  set artworkAccentColors(bool value) {
    _sharedPreferences.setBool('artworkAccentColors', value);
    settingsNotifier.sink.add('artworkAccentColors');
  }

  @override
  bool get autoPlayQueue => _sharedPreferences.getBool('autoPlayQueue') ?? true;

  @override
  set autoPlayQueue(bool value) {
    _sharedPreferences.setBool('autoPlayQueue', value);
    settingsNotifier.sink.add('autoPlayQueue');
  }

  @override
  bool get autoPlayQueueSynced => _sharedPreferences.getBool('autoPlayQueueSynced') ?? false;

  @override
  set autoPlayQueueSynced(bool value) {
    _sharedPreferences.setBool('autoPlayQueueSynced', value);
  }

  @override
  bool get pauseForInterruptions => _sharedPreferences.getBool('pauseForInterruptions') ?? true;

  @override
  set pauseForInterruptions(bool value) {
    _sharedPreferences.setBool('pauseForInterruptions', value);
    settingsNotifier.sink.add('pauseForInterruptions');
  }

  @override
  bool get keepSleepTimer => _sharedPreferences.getBool('keepSleepTimer') ?? false;

  @override
  set keepSleepTimer(bool value) {
    _sharedPreferences.setBool('keepSleepTimer', value);
    settingsNotifier.sink.add('keepSleepTimer');
  }

  @override
  String get sleepTimerWindow => _sharedPreferences.getString('sleepTimerWindow') ?? '';

  @override
  set sleepTimerWindow(String value) {
    _sharedPreferences.setString('sleepTimerWindow', value);
    settingsNotifier.sink.add('sleepTimerWindow');
  }

  @override
  bool get shakeToContinue => _sharedPreferences.getBool('shakeToContinue') ?? false;

  @override
  set shakeToContinue(bool value) {
    _sharedPreferences.setBool('shakeToContinue', value);
    settingsNotifier.sink.add('shakeToContinue');
  }

  @override
  ShakeSensitivity get shakeSensitivity => ShakeSensitivity.decode(_sharedPreferences.getString('shakeSensitivity'));

  @override
  set shakeSensitivity(ShakeSensitivity value) {
    _sharedPreferences.setString('shakeSensitivity', value.name);
    settingsNotifier.sink.add('shakeSensitivity');
  }

  @override
  bool get turnToContinue => _sharedPreferences.getBool('turnToContinue') ?? false;

  @override
  set turnToContinue(bool value) {
    _sharedPreferences.setBool('turnToContinue', value);
    settingsNotifier.sink.add('turnToContinue');
  }

  @override
  int get sleepFadeSeconds => (_sharedPreferences.getInt('sleepFadeSeconds') ?? defaultSleepFadeSeconds)
      .clamp(minSleepFadeSeconds, maxSleepFadeSeconds);

  @override
  set sleepFadeSeconds(int value) {
    _sharedPreferences.setInt('sleepFadeSeconds', value);
    settingsNotifier.sink.add('sleepFadeSeconds');
  }

  @override
  String get lastSleepTimer => _sharedPreferences.getString('lastSleepTimer') ?? '';

  @override
  set lastSleepTimer(String value) {
    _sharedPreferences.setString('lastSleepTimer', value);
  }

  @override
  String get language => _sharedPreferences.getString('language') ?? '';

  @override
  set language(String value) {
    _sharedPreferences.setString('language', value);
    settingsNotifier.sink.add('language');
  }

  @override
  AppSettings? settings;

  @override
  Stream<String> get settingsListener => settingsNotifier.stream;
}
