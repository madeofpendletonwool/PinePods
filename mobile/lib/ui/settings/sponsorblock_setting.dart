import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:provider/provider.dart';

/// Skip SponsorBlock segments in YouTube videos (#618), and which categories.
/// Stored on the server, so it applies to every client. Shows nothing until the
/// server answers, so an older server without SponsorBlock shows no setting.
class SponsorBlockSetting extends StatefulWidget {
  final PinepodsService? service;

  const SponsorBlockSetting({super.key, this.service});

  @override
  State<SponsorBlockSetting> createState() => _SponsorBlockSettingState();
}

class _SponsorBlockSettingState extends State<SponsorBlockSetting> {
  late final _service = widget.service ?? PinepodsService();
  SponsorBlockSettings? _settings;
  int? _userId;

  @override
  void initState() {
    super.initState();
    final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    if (settings.pinepodsServer == null || settings.pinepodsApiKey == null || settings.pinepodsUserId == null) {
      return;
    }
    _userId = settings.pinepodsUserId;
    _service.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
    _service.getSponsorBlockSettings(_userId!).then((s) {
      if (mounted) setState(() => _settings = s);
    }).catchError((_) {});
  }

  Future<void> _save(bool enabled, List<String> categories) async {
    final previous = _settings;
    setState(() => _settings = SponsorBlockSettings(available: true, enabled: enabled, categories: categories));
    try {
      final stored = await _service.updateSponsorBlockSettings(_userId!, enabled, categories);
      if (mounted) setState(() => _settings = stored);
    } catch (_) {
      if (!mounted) return;
      setState(() => _settings = previous);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(L.of(context)!.sponsorblock_failed_to_save)),
      );
    }
  }

  List<(String, String, String)> _categories(AppLocalizations l) => [
        ('sponsor', l.sponsorblock_sponsor, l.sponsorblock_sponsor_description),
        ('selfpromo', l.sponsorblock_selfpromo, l.sponsorblock_selfpromo_description),
        ('interaction', l.sponsorblock_interaction, l.sponsorblock_interaction_description),
        ('intro', l.sponsorblock_intro, l.sponsorblock_intro_description),
        ('outro', l.sponsorblock_outro, l.sponsorblock_outro_description),
        ('preview', l.sponsorblock_preview, l.sponsorblock_preview_description),
        ('hook', l.sponsorblock_hook, l.sponsorblock_hook_description),
        ('filler', l.sponsorblock_filler, l.sponsorblock_filler_description),
        ('music_offtopic', l.sponsorblock_music_offtopic, l.sponsorblock_music_offtopic_description),
      ];

  @override
  Widget build(BuildContext context) {
    final settings = _settings;
    if (settings == null) return const SizedBox.shrink();
    final l = L.of(context)!;
    final on = settings.available && settings.enabled;
    return Column(
      children: [
        SwitchListTile(
          secondary: const Icon(PhosphorIconsRegular.fastForward),
          title: Text(l.sponsorblock),
          subtitle: Text(settings.available ? l.sponsorblock_description : l.sponsorblock_unavailable),
          value: on,
          onChanged: settings.available ? (v) => _save(v, settings.categories) : null,
        ),
        if (on)
          for (final (category, name, description) in _categories(l))
            CheckboxListTile(
              contentPadding: const EdgeInsets.only(left: 72, right: 24),
              title: Text(name),
              subtitle: Text(description),
              value: settings.categories.contains(category),
              onChanged: (checked) => _save(true, [
                ...settings.categories.where((c) => c != category),
                if (checked == true) category,
              ]),
            ),
      ],
    );
  }
}
