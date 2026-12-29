// lib/ui/settings/new_podcast_settings.dart
// Options a podcast starts with when the user subscribes (#592), kept on the server. Podcasts they
// already have only change through "Apply to all", which asks first.
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:provider/provider.dart';

class NewPodcastSettingsPage extends StatefulWidget {
  /// For tests; the signed-in server otherwise.
  final PinepodsService? service;
  final int? userId;

  const NewPodcastSettingsPage({super.key, this.service, this.userId});

  @override
  State<NewPodcastSettingsPage> createState() => _NewPodcastSettingsPageState();
}

class _NewPodcastSettingsPageState extends State<NewPodcastSettingsPage> {
  late final PinepodsService _service = widget.service ?? PinepodsService();
  late int _userId;
  Map<String, bool>? _defaults;
  bool _unavailable = false;

  @override
  void initState() {
    super.initState();
    if (widget.service != null) {
      _userId = widget.userId!;
    } else {
      final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
      if (settings.pinepodsServer == null || settings.pinepodsApiKey == null || settings.pinepodsUserId == null) {
        _unavailable = true;
        return;
      }
      _userId = settings.pinepodsUserId!;
      _service.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
    }
    _service.getNewPodcastDefaults(_userId).then((defaults) {
      if (mounted) setState(() => _defaults = defaults);
    }).catchError((_) {
      if (mounted) setState(() => _unavailable = true);
    });
  }

  void _say(String message) => ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));

  Future<void> _set(String option, bool enabled) async {
    final previous = _defaults!;
    setState(() => _defaults = {...previous, option: enabled});
    try {
      final saved = await _service.setNewPodcastDefault(_userId, option, enabled);
      if (mounted) setState(() => _defaults = saved);
    } catch (_) {
      if (!mounted) return;
      setState(() => _defaults = previous);
      _say(L.of(context)!.new_podcast_defaults_failed);
    }
  }

  Future<void> _applyToAll(String option, String label) async {
    final enabled = _defaults![option] == true;
    final l = L.of(context)!;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(l.apply_to_all_podcasts_title),
        content: Text(enabled ? l.apply_to_all_podcasts_on(label) : l.apply_to_all_podcasts_off(label)),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
          TextButton(onPressed: () => Navigator.pop(context, true), child: Text(l.apply_to_all_podcasts)),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    try {
      final count = await _service.applyOptionToPodcasts(_userId, option, enabled);
      if (mounted) _say(l.apply_to_all_podcasts_done(count));
    } catch (_) {
      if (mounted) _say(l.new_podcast_defaults_failed);
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final defaults = _defaults;
    final options = [
      if (ServerFeatures.current.value.serverDownloads)
        ('auto_download', l.new_podcast_auto_download, l.new_podcast_auto_download_description),
      ('notifications', l.new_podcast_notifications, l.new_podcast_notifications_description),
      ('auto_play_next', l.new_podcast_auto_play_next, l.new_podcast_auto_play_next_description),
      ('trim_silence', l.new_podcast_trim_silence, l.new_podcast_trim_silence_description),
    ];
    return Scaffold(
      appBar: AppBar(title: Text(l.new_podcast_settings)),
      body: _unavailable
          ? Center(
              child: Padding(
                padding: const EdgeInsets.all(24),
                child: Text(l.new_podcast_defaults_unavailable, textAlign: TextAlign.center),
              ),
            )
          : defaults == null
              ? const Center(child: CircularProgressIndicator())
              : ListView(
                  children: [
                    Padding(
                      padding: const EdgeInsets.fromLTRB(16, 16, 16, 8),
                      child: Text(l.new_podcast_settings_description, style: Theme.of(context).textTheme.bodySmall),
                    ),
                    for (final (option, label, description) in options) ...[
                      SwitchListTile.adaptive(
                        title: Text(label),
                        subtitle: Text(description),
                        value: defaults[option] == true,
                        onChanged: (value) => _set(option, value),
                      ),
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                        child: Align(
                          alignment: AlignmentDirectional.centerStart,
                          child: TextButton(
                            onPressed: () => _applyToAll(option, label),
                            child: Text(l.apply_to_all_podcasts),
                          ),
                        ),
                      ),
                    ],
                  ],
                ),
    );
  }
}
