// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/sleep.dart';

abstract class SettingsService {
  AppSettings? get settings;

  set settings(AppSettings? settings);

  bool get themeDarkMode;

  set themeDarkMode(bool value);

  String get theme;

  /// Whether the app follows the device's light/dark mode, and the theme for
  /// each (null until chosen).
  bool get matchSystemTheme;
  set matchSystemTheme(bool value);
  String? get lightTheme;
  set lightTheme(String? value);
  String? get darkTheme;
  set darkTheme(String? value);

  set theme(String value);

  bool get markDeletedEpisodesAsPlayed;

  set markDeletedEpisodesAsPlayed(bool value);

  bool get deleteDownloadedPlayedEpisodes;

  set deleteDownloadedPlayedEpisodes(bool value);

  bool get storeDownloadsSDCard;

  set storeDownloadsSDCard(bool value);

  set playbackSpeed(double playbackSpeed);

  double get playbackSpeed;

  set searchProvider(String provider);

  String get searchProvider;

  set externalLinkConsent(bool consent);

  bool get externalLinkConsent;

  set autoOpenNowPlaying(bool autoOpenNowPlaying);

  bool get autoOpenNowPlaying;

  set showFunding(bool show);

  bool get showFunding;

  set autoUpdateEpisodePeriod(int period);

  int get autoUpdateEpisodePeriod;

  set trimSilence(bool trim);

  bool get trimSilence;

  set volumeBoost(bool boost);

  bool get volumeBoost;

  set fastForwardInterval(int seconds);

  int get fastForwardInterval;

  set rewindInterval(int seconds);

  int get rewindInterval;

  set layoutMode(int mode);

  int get layoutMode;

  /// Only run automatic downloads (per-podcast auto-download, queue auto-download
  /// and server mirror) while connected to WiFi. Manual downloads are unaffected.
  bool get autoDownloadWifiOnly;
  set autoDownloadWifiOnly(bool value);

  /// When an episode already exists as a server download, pull the bytes from the
  /// server's copy instead of the original feed URL. Falls back to the source URL
  /// when the server does not have it.
  bool get preferServerDownloadSource;
  set preferServerDownloadSource(bool value);

  bool get pinepodsUseGravatar;
  set pinepodsUseGravatar(bool value);

  /// Number of leading queue episodes to keep downloaded locally. 0 disables the
  /// feature.
  int get autoDownloadQueueCount;
  set autoDownloadQueueCount(int value);

  /// Keep the device's local downloads mirrored to the server's downloaded
  /// episodes (two-way: add new, prune removed).
  bool get mirrorServerDownloads;
  set mirrorServerDownloads(bool value);

  /// Remove device downloads older than this many days. 0 disables it.
  int get deleteDownloadsAfterDays;
  set deleteDownloadsAfterDays(int value);

  /// Episode card play button style: ring, outline, bare or tinted.
  String get playButtonStyle;
  set playButtonStyle(String value);

  /// Tint episode cards with a colour pulled from the podcast artwork.
  bool get artworkAccentColors;
  set artworkAccentColors(bool value);

  /// When an episode ends, start the next one in the queue.
  bool get autoPlayQueue;
  set autoPlayQueue(bool value);

  /// Whether [autoPlayQueue] has been matched with the account's setting yet. It used to be
  /// kept on the device only.
  bool get autoPlayQueueSynced;
  set autoPlayQueueSynced(bool value);

  /// Android: pause (rather than lower the volume) when another app plays a
  /// short sound such as a notification.
  bool get pauseForInterruptions;
  set pauseForInterruptions(bool value);

  /// Start the last sleep timer again whenever playback starts. Off by default.
  bool get keepSleepTimer;
  set keepSleepTimer(bool value);

  /// Limits [keepSleepTimer] to a time of day, as "fromMinutes-toMinutes"
  /// (minutes after midnight; may wrap past midnight). Empty means any time.
  String get sleepTimerWindow;
  set sleepTimerWindow(String value);

  /// Android: a shake as the sleep timer ends, or just after, continues
  /// playback. Off by default.
  bool get shakeToContinue;
  set shakeToContinue(bool value);

  ShakeSensitivity get shakeSensitivity;
  set shakeSensitivity(ShakeSensitivity value);

  /// With [shakeToContinue], turning the phone over does the same. Off by default.
  bool get turnToContinue;
  set turnToContinue(bool value);

  /// How many seconds a timed sleep fades the volume out before it pauses.
  int get sleepFadeSeconds;
  set sleepFadeSeconds(int value);

  /// The last sleep timer picked (see Sleep.encode); empty if none.
  String get lastSleepTimer;
  set lastSleepTimer(String value);

  /// UI language code (e.g. en, pt-BR, zh-Hans); empty follows the device.
  String get language;
  set language(String value);

  Stream<String> get settingsListener;

  String? get pinepodsServer;
  set pinepodsServer(String? value);

  String? get pinepodsApiKey;
  set pinepodsApiKey(String? value);

  int? get pinepodsUserId;
  set pinepodsUserId(int? value);

  String? get pinepodsUsername;
  set pinepodsUsername(String? value);

  String? get pinepodsEmail;
  set pinepodsEmail(String? value);

  List<String> get bottomBarOrder;
  set bottomBarOrder(List<String> value);

  List<String> get bottomBarHidden;
  set bottomBarHidden(List<String> value);

  String get topBarShortcut;
  set topBarShortcut(String value);
}
