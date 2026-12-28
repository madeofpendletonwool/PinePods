// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/core/download_cleanup.dart';
import 'package:pinepods_mobile/core/utils.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/settings/episode_refresh.dart';
import 'package:pinepods_mobile/ui/settings/search_provider.dart';
import 'package:pinepods_mobile/ui/settings/plugins.dart';
import 'package:pinepods_mobile/ui/settings/queue_position_setting.dart';
import 'package:pinepods_mobile/ui/settings/auto_queue_default_setting.dart';
import 'package:pinepods_mobile/ui/settings/recap_setting.dart';
import 'package:pinepods_mobile/ui/settings/sponsorblock_setting.dart';
import 'package:pinepods_mobile/ui/settings/new_podcast_settings.dart';
import 'package:pinepods_mobile/ui/settings/server_download_defaults.dart';
import 'package:pinepods_mobile/ui/settings/settings_section_label.dart';
import 'package:pinepods_mobile/ui/settings/bottom_bar_order.dart';
import 'package:pinepods_mobile/ui/widgets/action_text.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/ui/settings/server_addresses_section.dart';
import 'package:pinepods_mobile/ui/widgets/certificate_import_section.dart';
import 'package:pinepods_mobile/ui/widgets/custom_headers_section.dart';
import 'package:pinepods_mobile/ui/settings/pinepods_login.dart';
import 'package:pinepods_mobile/ui/debug/debug_logs_page.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/ui/pinepods/labels.dart';
import 'package:flutter/services.dart';
import 'package:flutter_dialogs/flutter_dialogs.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/utils/l10n_labels.dart';
import 'package:pinepods_mobile/l10n/app_locale.dart';
import 'package:pinepods_mobile/services/language/account_language.dart';

/// This is the settings page and allows the user to select various
/// options for the app.
///
/// This is a self contained page and so, unlike the other forms, talks directly
/// to a settings service rather than a BLoC. Whilst this deviates slightly from
/// the overall architecture, adding a BLoC to simply be consistent with the rest
/// of the application would add unnecessary complexity.
///
/// This page is built with both Android & iOS in mind. However, the
/// rest of the application is not prepared for iOS design; this
/// is in preparation for the iOS version.
class Settings extends StatefulWidget {
  const Settings({
    super.key,
  });

  @override
  State<Settings> createState() => _SettingsState();
}

class _SettingsState extends State<Settings> {
  bool sdcard = false;

  Widget _buildList(BuildContext context) {
    var settingsBloc = Provider.of<SettingsBloc>(context);
    var podcastBloc = Provider.of<PodcastBloc>(context);

    return StreamBuilder<AppSettings>(
        stream: settingsBloc.settings,
        initialData: settingsBloc.currentSettings,
        builder: (context, snapshot) {
          return ListView(
            children: [
              SettingsDividerLabel(label: L.of(context)!.settings_personalisation_divider_label),
              const Divider(),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.globe),
                  title: Text(L.of(context)!.language),
                  trailing: DropdownButton<String>(
                    value: appLanguages.containsKey(snapshot.data!.language) ? snapshot.data!.language : '',
                    underline: Container(),
                    items: [
                      DropdownMenuItem(value: '', child: Text(L.of(context)!.language_system_default)),
                      for (final entry in appLanguages.entries)
                        DropdownMenuItem(value: entry.key, child: Text(entry.value)),
                    ],
                    onChanged: (value) {
                      if (value != null) _setLanguage(settingsBloc, snapshot.data!, value);
                    },
                  ),
                ),
              ),
              if (snapshot.data!.pinepodsUserId != null)
                MergeSemantics(
                  child: ListTile(
                    leading: const Icon(PhosphorIconsRegular.userCircle),
                    title: Text(L.of(context)!.show_my_gravatar),
                    subtitle: Text(L.of(context)!.show_my_gravatar_description),
                    trailing: Switch.adaptive(
                      value: snapshot.data!.pinepodsUseGravatar,
                      onChanged: (value) => _setUseGravatar(settingsBloc, snapshot.data!, value),
                    ),
                  ),
                ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.circleHalf),
                  title: Text(L.of(context)!.theme_match_system),
                  subtitle: Text(L.of(context)!.theme_match_system_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.matchSystemTheme,
                    onChanged: settingsBloc.setMatchSystemTheme,
                  ),
                ),
              ),
              if (snapshot.data!.matchSystemTheme) ...[
                ThemePicker(
                  label: L.of(context)!.theme_light,
                  icon: PhosphorIconsRegular.sun,
                  selected: ThemeRegistry.lightKey(snapshot.data!),
                  dark: false,
                  onChanged: settingsBloc.setLightTheme,
                ),
                ThemePicker(
                  label: L.of(context)!.theme_dark,
                  icon: PhosphorIconsRegular.moon,
                  selected: ThemeRegistry.darkKey(snapshot.data!),
                  dark: true,
                  onChanged: settingsBloc.setDarkTheme,
                ),
              ] else
                ThemePicker(
                  label: L.of(context)!.settings_theme_switch_label,
                  icon: PhosphorIconsRegular.palette,
                  selected: snapshot.data!.theme,
                  onChanged: settingsBloc.setTheme,
                ),
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(L.of(context)!.play_button_style, style: Theme.of(context).textTheme.titleMedium),
                    const SizedBox(height: 12),
                    SizedBox(
                      width: double.infinity,
                      child: SegmentedButton<String>(
                        showSelectedIcon: false,
                        segments: [
                          ButtonSegment(value: 'ring', label: Text(L.of(context)!.play_button_ring), icon: const Icon(PhosphorIconsRegular.circleNotch)),
                          ButtonSegment(value: 'outline', label: Text(L.of(context)!.play_button_outline), icon: const Icon(PhosphorIconsRegular.playCircle)),
                          ButtonSegment(value: 'bare', label: Text(L.of(context)!.play_button_bare), icon: const Icon(PhosphorIconsFill.play)),
                          ButtonSegment(value: 'tinted', label: Text(L.of(context)!.play_button_tinted), icon: const Icon(PhosphorIconsFill.playCircle)),
                        ],
                        selected: {snapshot.data!.playButtonStyle},
                        onSelectionChanged: (s) => settingsBloc.setPlayButtonStyle(s.first),
                      ),
                    ),
                  ],
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.eyedropper),
                  title: Text(L.of(context)!.artwork_colours),
                  subtitle: Text(L.of(context)!.artwork_colours_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.artworkAccentColors,
                    onChanged: (value) => settingsBloc.setArtworkAccentColors(value),
                  ),
                ),
              ),
              sdcard
                  ? MergeSemantics(
                      child: ListTile(
                        title: Text(L.of(context)!.settings_download_sd_card_label),
                        trailing: Switch.adaptive(
                          value: snapshot.data!.storeDownloadsSDCard,
                          onChanged: (value) => sdcard
                              ? setState(() {
                                  if (value) {
                                    _showStorageDialog(enableExternalStorage: true);
                                  } else {
                                    _showStorageDialog(enableExternalStorage: false);
                                  }

                                  settingsBloc.storeDownloadonSDCard(value);
                                })
                              : null,
                        ),
                      ),
                    )
                  : const SizedBox(
                      height: 0,
                      width: 0,
                    ),
              SettingsDividerLabel(label: L.of(context)!.settings_navigation),
              const Divider(),
              ListTile(
                title: Text(L.of(context)!.reorganize_bottom_bar),
                subtitle: Text(L.of(context)!.reorganize_bottom_bar_description),
                leading: const Icon(PhosphorIconsRegular.list),
                onTap: () {
                  Navigator.push(
                    context,
                    MaterialPageRoute(
                      builder: (context) => const BottomBarOrderWidget(),
                    ),
                  );
                },
              ),
              SettingsDividerLabel(label: L.of(context)!.settings_playback_divider_label),
              const Divider(),
              MergeSemantics(
                child: ListTile(
                  title: Text(L.of(context)!.settings_auto_open_now_playing),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.autoOpenNowPlaying,
                    onChanged: (value) => setState(() => settingsBloc.setAutoOpenNowPlaying(value)),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsFill.fastForward),
                  title: Text(L.of(context)!.fast_forward_interval),
                  trailing: _buildIntervalDropdown(
                    context: context,
                    value: snapshot.data!.fastForwardInterval,
                    options: const [10, 15, 30, 45, 60],
                    onChanged: (value) => settingsBloc.setFastForwardInterval(value),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsFill.rewind),
                  title: Text(L.of(context)!.rewind_interval),
                  trailing: _buildIntervalDropdown(
                    context: context,
                    value: snapshot.data!.rewindInterval,
                    options: const [5, 10, 15, 30, 45],
                    onChanged: (value) => settingsBloc.setRewindInterval(value),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.skipForward),
                  title: Text(L.of(context)!.auto_play_queue),
                  subtitle: Text(L.of(context)!.auto_play_queue_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.autoPlayQueue,
                    onChanged: (value) => _setAutoPlayQueue(settingsBloc, value),
                  ),
                ),
              ),
              if (defaultTargetPlatform == TargetPlatform.android)
                MergeSemantics(
                  child: ListTile(
                    leading: const Icon(PhosphorIconsRegular.bellSimple),
                    title: Text(L.of(context)!.pause_for_interruptions),
                    subtitle: Text(L.of(context)!.pause_for_interruptions_description),
                    trailing: Switch.adaptive(
                      value: snapshot.data!.pauseForInterruptions,
                      onChanged: (value) => settingsBloc.setPauseForInterruptions(value),
                    ),
                  ),
                ),
              const QueuePositionSetting(),
              const AutoQueueDefaultSetting(),
              const SponsorBlockSetting(),
              const RecapSetting(),
              ListTile(
                leading: const Icon(PhosphorIconsRegular.plusCircle),
                title: Text(L.of(context)!.new_podcast_settings),
                subtitle: Text(L.of(context)!.new_podcast_settings_description),
                trailing: const Icon(PhosphorIconsRegular.caretRight, size: 16),
                onTap: () => Navigator.push(
                  context,
                  MaterialPageRoute<void>(builder: (context) => const NewPodcastSettingsPage()),
                ),
              ),
              ListTile(
                leading: const Icon(PhosphorIconsRegular.tray),
                title: Text(L.of(context)!.inbox_and_labels),
                subtitle: Text(L.of(context)!.labels_description),
                trailing: const Icon(PhosphorIconsRegular.caretRight, size: 16),
                onTap: () => Navigator.push(
                  context,
                  MaterialPageRoute<void>(builder: (context) => const InboxSettingsPage()),
                ),
              ),
              const SearchProviderWidget(),
              const PluginsSettingsEntry(),
              SettingsDividerLabel(label: L.of(context)!.download_management),
              const Divider(),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.wifiHigh),
                  title: Text(L.of(context)!.auto_download_wifi_only),
                  subtitle: Text(
                      L.of(context)!.auto_download_wifi_only_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.autoDownloadWifiOnly,
                    onChanged: (value) => setState(() => settingsBloc.setAutoDownloadWifiOnly(value)),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsFill.cloudArrowDown),
                  title: Text(L.of(context)!.prefer_server_download_source),
                  subtitle: Text(
                      L.of(context)!.prefer_server_download_source_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.preferServerDownloadSource,
                    onChanged: (value) => setState(() => settingsBloc.setPreferServerDownloadSource(value)),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.listChecks),
                  title: Text(L.of(context)!.auto_download_queued),
                  subtitle: Text(L.of(context)!.auto_download_queued_description),
                  trailing: _buildCountDropdown(
                    context: context,
                    value: snapshot.data!.autoDownloadQueueCount,
                    options: const [0, 1, 2, 3, 5, 10],
                    onChanged: (value) => settingsBloc.setAutoDownloadQueueCount(value),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.arrowsClockwise),
                  title: Text(L.of(context)!.mirror_server_downloads),
                  subtitle: Text(
                      L.of(context)!.mirror_server_downloads_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.mirrorServerDownloads,
                    onChanged: (value) => setState(() => settingsBloc.setMirrorServerDownloads(value)),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.checks),
                  title: Text(L.of(context)!.delete_downloads_when_finished),
                  subtitle: Text(
                      L.of(context)!.delete_downloads_when_finished_description),
                  trailing: Switch.adaptive(
                    value: snapshot.data!.deleteDownloadedPlayedEpisodes,
                    onChanged: (value) => setState(() => settingsBloc.deleteDownloadedPlayedEpisodes(value)),
                  ),
                ),
              ),
              MergeSemantics(
                child: ListTile(
                  leading: const Icon(PhosphorIconsRegular.clockCountdown),
                  title: Text(L.of(context)!.delete_downloads_after),
                  subtitle: Text(L.of(context)!.delete_downloads_after_description),
                  trailing: DropdownButton<int>(
                    value: snapshot.data!.deleteDownloadsAfterDays,
                    underline: Container(),
                    items: [
                      for (final d in {...deleteAfterDayChoices, snapshot.data!.deleteDownloadsAfterDays})
                        DropdownMenuItem(value: d, child: Text(deleteAfterDaysLabel(context, d))),
                    ],
                    onChanged: (value) {
                      if (value != null) setState(() => settingsBloc.setDeleteDownloadsAfterDays(value));
                    },
                  ),
                ),
              ),
              SettingsDividerLabel(label: L.of(context)!.server_downloads_title),
              const Divider(),
              const ServerDownloadDefaults(),
              SettingsDividerLabel(label: L.of(context)!.settings_debug),
              const Divider(),
              ListTile(
                title: Text(L.of(context)!.app_logs),
                subtitle: Text(L.of(context)!.app_logs_description),
                leading: const Icon(PhosphorIconsRegular.bug),
                onTap: () {
                  Navigator.push(
                    context,
                    MaterialPageRoute(
                      builder: (context) => const DebugLogsPage(),
                    ),
                  );
                },
              ),
              SettingsDividerLabel(label: L.of(context)!.certificates),
              const Divider(),
              const Padding(
                padding: EdgeInsets.symmetric(horizontal: 16.0),
                child: CertificateImportSection(),
              ),
              SettingsDividerLabel(label: L.of(context)!.custom_headers),
              const Divider(),
              const Padding(
                padding: EdgeInsets.symmetric(horizontal: 16.0),
                child: CustomHeadersSection(),
              ),
              const ServerAddressesSection(),
              const PinepodsLoginWidget(),
              const _WebAppInfoWidget(),
            ],
          );
        });
  }

  /// Dropdown for selecting a skip interval (in seconds). Ensures the
  /// currently-stored value is always selectable even if it isn't one of the
  /// preset options.
  /// Applies [code] here and saves it to the account, like the web app's
  /// language setting. Empty means follow the device language.
  Future<void> _setLanguage(SettingsBloc settingsBloc, AppSettings settings, String code) async {
    settingsBloc.setLanguage(code);
    final server = settings.pinepodsServer;
    final apiKey = settings.pinepodsApiKey;
    final userId = settings.pinepodsUserId;
    if (server == null || apiKey == null || userId == null) return;
    await AccountLanguage.save(
      server: server,
      apiKey: apiKey,
      userId: userId,
      language: code.isEmpty ? null : code,
    );
  }

  Future<void> _setUseGravatar(SettingsBloc settingsBloc, AppSettings settings, bool value) async {
    final previous = settings.pinepodsUseGravatar;
    settingsBloc.setPinepodsUseGravatar(value);
    final service = PinepodsService()..setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
    if (!await service.setUseGravatar(settings.pinepodsUserId!, value)) {
      settingsBloc.setPinepodsUseGravatar(previous);
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(L.of(context)!.could_not_update_gravatar)));
      }
    }
  }

  Future<void> _setAutoPlayQueue(SettingsBloc settingsBloc, bool value) async {
    if (await settingsBloc.setAutoPlayQueue(value) || !mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(L.of(context)!.failed_to_update_auto_play_queue)));
  }

  Widget _buildIntervalDropdown({
    required BuildContext context,
    required int value,
    required List<int> options,
    required ValueChanged<int> onChanged,
  }) {
    final items = <int>{...options, value}.toList()..sort();
    return DropdownButton<int>(
      value: value,
      underline: Container(),
      items: items
          .map((seconds) => DropdownMenuItem<int>(
                value: seconds,
                child: Text('${seconds}s'),
              ))
          .toList(),
      onChanged: (newValue) {
        if (newValue != null) {
          setState(() => onChanged(newValue));
        }
      },
    );
  }

  /// Dropdown for selecting a small count (0 shown as "Off"). Ensures the stored
  /// value is always selectable even if not one of the preset options.
  Widget _buildCountDropdown({
    required BuildContext context,
    required int value,
    required List<int> options,
    required ValueChanged<int> onChanged,
  }) {
    final items = <int>{...options, value}.toList()..sort();
    return DropdownButton<int>(
      value: value,
      underline: Container(),
      items: items
          .map((count) => DropdownMenuItem<int>(
                value: count,
                child: Text(count == 0 ? 'Off' : '$count'),
              ))
          .toList(),
      onChanged: (newValue) {
        if (newValue != null) {
          setState(() => onChanged(newValue));
        }
      },
    );
  }

  Widget _buildAndroid(BuildContext context) {
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: Theme.of(context).appBarTheme.systemOverlayStyle!,
      child: Scaffold(
        appBar: AppBar(
          elevation: 0.0,
          title: Text(
            L.of(context)!.settings_label,
          ),
        ),
        body: _buildList(context),
      ),
    );
  }

  Widget _buildIos(BuildContext context) {
    return CupertinoPageScaffold(
      navigationBar: CupertinoNavigationBar(
        padding: const EdgeInsetsDirectional.all(0.0),
        leading: CupertinoButton(
            child: const Icon(PhosphorIconsRegular.caretLeft),
            onPressed: () {
              Navigator.pop(context);
            }),
        middle: Text(
          L.of(context)!.settings_label,
          style: TextStyle(color: Theme.of(context).colorScheme.primary),
        ),
        backgroundColor: Theme.of(context).colorScheme.surface,
      ),
      child: Material(child: _buildList(context)),
    );
  }

  void _showStorageDialog({required bool enableExternalStorage}) {
    showPlatformDialog<void>(
      context: context,
      useRootNavigator: false,
      builder: (_) => BasicDialogAlert(
        title: Text(L.of(context)!.settings_download_switch_label),
        content: Text(
          enableExternalStorage
              ? L.of(context)!.settings_download_switch_card
              : L.of(context)!.settings_download_switch_internal,
        ),
        actions: <Widget>[
          BasicDialogAction(
            title: Text(
              L.of(context)!.ok_button_label,
            ),
            onPressed: () {
              Navigator.pop(context);
            },
          ),
        ],
      ),
    );
  }

  @override
  Widget build(context) {
    switch (defaultTargetPlatform) {
      case TargetPlatform.android:
        return _buildAndroid(context);
      case TargetPlatform.iOS:
        return _buildIos(context);
      default:
        assert(false, 'Unexpected platform $defaultTargetPlatform');
        return _buildAndroid(context);
    }
  }

  @override
  void initState() {
    super.initState();
    // It may have been changed in another app.
    Provider.of<SettingsBloc>(context, listen: false).syncAutoPlayQueue();

    hasExternalStorage().then((value) {
      setState(() {
        sdcard = value;
      });
    });
  }
}

class _WebAppInfoWidget extends StatelessWidget {
  const _WebAppInfoWidget();

  @override
  Widget build(BuildContext context) {
    return Consumer<SettingsBloc>(
      builder: (context, settingsBloc, child) {
        final settings = settingsBloc.currentSettings;
        final serverUrl = settings.pinepodsServer;

        // Only show if user is connected to a server
        if (serverUrl == null || serverUrl.isEmpty) {
          return const SizedBox.shrink();
        }

        return Padding(
          padding: const EdgeInsets.all(16.0),
          child: Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Icon(
                        PhosphorIconsRegular.globe,
                        color: Theme.of(context).primaryColor,
                        size: 20,
                      ),
                      const SizedBox(width: 8),
                      Text(
                        L.of(context)!.web_app_settings,
                        style: TextStyle(
                          fontWeight: FontWeight.bold,
                          color: Theme.of(context).primaryColor,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  Text(
                    L.of(context)!.web_app_settings_description(ServerConnection.instance.publicAddress ?? serverUrl),
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}

/// A dropdown of themes: all of them, or only the light or dark ones.
class ThemePicker extends StatelessWidget {
  final String label;
  final IconData icon;
  final String selected;
  final bool? dark;
  final ValueChanged<String> onChanged;

  const ThemePicker({
    super.key,
    required this.label,
    required this.icon,
    required this.selected,
    this.dark,
    required this.onChanged,
  });

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    // The selected theme is always listed: one chosen on the web can be dark there and light here.
    final offered = ThemeRegistry.themeList.where((t) => dark == null || t.isDark == dark || t.key == selected);

    return MergeSemantics(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16.0, vertical: 8.0),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(label, style: theme.textTheme.titleMedium),
            const SizedBox(height: 8),
            Text(
              ThemeRegistry.getTheme(selected).description,
              style: theme.textTheme.bodyMedium?.copyWith(
                color: theme.colorScheme.onSurface.withOpacity(0.7),
              ),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                Icon(icon, size: 20),
                const SizedBox(width: 12),
                Expanded(
                  child: DropdownButton<String>(
                    value: selected,
                    isExpanded: true,
                    underline: Container(),
                    items: [
                      for (final option in offered)
                        DropdownMenuItem<String>(
                          value: option.key,
                          child: Row(
                            children: [
                              Container(
                                width: 16,
                                height: 16,
                                decoration: BoxDecoration(
                                  color: option.isDark ? Colors.grey[800] : Colors.grey[200],
                                  border: Border.all(color: option.themeData.colorScheme.primary, width: 2),
                                  borderRadius: BorderRadius.circular(8),
                                ),
                              ),
                              const SizedBox(width: 8),
                              Expanded(child: Text(option.name, overflow: TextOverflow.ellipsis)),
                            ],
                          ),
                        ),
                    ],
                    onChanged: (value) {
                      if (value != null) onChanged(value);
                    },
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
