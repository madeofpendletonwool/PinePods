// lib/ui/settings/server_download_defaults.dart
//
// The user's defaults for downloads kept on the Pinepods server: delete an
// episode's server download once it's finished, and delete server downloads
// after a number of days, and keep only the latest automatic downloads. Each podcast's "Server downloads" sheet can override
// them. Hidden until signed in to a server.
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/core/download_cleanup.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/utils/l10n_labels.dart';
import 'package:pinepods_mobile/l10n/L.dart';

class ServerDownloadDefaults extends StatefulWidget {
  const ServerDownloadDefaults({super.key});

  @override
  State<ServerDownloadDefaults> createState() => _ServerDownloadDefaultsState();
}

class _ServerDownloadDefaultsState extends State<ServerDownloadDefaults> {
  final PinepodsService _service = PinepodsService();
  int? _userId;
  bool _loaded = false;
  bool _deleteWhenFinished = false;
  int _deleteAfterDays = 0;

  /// Null on servers without the setting.
  int? _keepLatest;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final settings =
        Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    if (settings.pinepodsServer == null ||
        settings.pinepodsApiKey == null ||
        settings.pinepodsUserId == null) {
      return;
    }
    _service.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
    _userId = settings.pinepodsUserId!;
    try {
      final finished = await _service.getAutoDeleteOnComplete(_userId!);
      final days = await _service.getAutoDeleteDays(_userId!);
      final keepLatest = await _service.getKeepLatestDownloads(_userId!);
      if (!mounted) return;
      setState(() {
        _deleteWhenFinished = finished.enabled;
        _deleteAfterDays = days.days;
        _keepLatest = keepLatest?.count;
        _loaded = true;
      });
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    if (!_loaded || _userId == null) return const SizedBox.shrink();
    final userId = _userId!;
    return Column(
      children: [
        MergeSemantics(
          child: ListTile(
            leading: const Icon(PhosphorIconsRegular.checks),
            title: Text(L.of(context)!.delete_server_downloads_when_finished),
            subtitle: Text(
                L.of(context)!.delete_server_downloads_when_finished_description),
            trailing: Switch.adaptive(
              value: _deleteWhenFinished,
              onChanged: (value) async {
                if (await _service.setAutoDeleteOnCompleteDefault(userId, value)) {
                  setState(() => _deleteWhenFinished = value);
                }
              },
            ),
          ),
        ),
        MergeSemantics(
          child: ListTile(
            leading: const Icon(PhosphorIconsRegular.clockCountdown),
            title: Text(L.of(context)!.delete_server_downloads_after),
            subtitle: Text(L.of(context)!.delete_server_downloads_after_description),
            trailing: DropdownButton<int>(
              value: _deleteAfterDays,
              onChanged: (value) async {
                if (value == null) return;
                if (await _service.setAutoDeleteDaysDefault(userId, value)) {
                  setState(() => _deleteAfterDays = value);
                }
              },
              items: [
                for (final d in {...deleteAfterDayChoices, _deleteAfterDays})
                  DropdownMenuItem(value: d, child: Text(deleteAfterDaysLabel(context, d))),
              ],
            ),
          ),
        ),
        if (_keepLatest case final keepLatest?)
          MergeSemantics(
            child: ListTile(
              leading: const Icon(PhosphorIconsRegular.stack),
              title: Text(L.of(context)!.keep_latest_downloads),
              subtitle: Text(L.of(context)!.keep_latest_downloads_default_description),
              trailing: DropdownButton<int>(
                value: keepLatest,
                onChanged: (value) async {
                  if (value == null) return;
                  if (await _service.setKeepLatestDownloadsDefault(userId, value) && mounted) {
                    setState(() => _keepLatest = value);
                  }
                },
                items: [
                  for (final n in {...keepLatestChoices, keepLatest})
                    DropdownMenuItem(value: n, child: Text(keepLatestLabel(context, n))),
                ],
              ),
            ),
          ),
      ],
    );
  }
}
