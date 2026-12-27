import 'dart:async';

import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/ask.dart';

/// Whether and when a recap is offered on going on with an episode. Stored on the server, so it
/// applies to every client. Nothing while the server has no language model to make one.
class RecapSetting extends StatelessWidget {
  const RecapSetting({super.key});

  @override
  Widget build(BuildContext context) => AskOnly(builder: (_, _) => const _RecapSetting());
}

class _RecapSetting extends StatefulWidget {
  const _RecapSetting();

  @override
  State<_RecapSetting> createState() => _RecapSettingState();
}

class _RecapSettingState extends State<_RecapSetting> {
  RecapSettings? _settings;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    try {
      final settings = await AskService.instance.recapSettings();
      if (mounted) setState(() => _settings = settings);
    } catch (_) {
      // An older server doesn't have it.
    }
  }

  Future<void> _set(RecapSettings wanted) async {
    final previous = _settings;
    setState(() => _settings = wanted);
    try {
      final stored = await AskService.instance.setRecapSettings(mode: wanted.mode, days: wanted.days);
      if (mounted) setState(() => _settings = stored);
    } catch (_) {
      if (!mounted) return;
      setState(() => _settings = previous);
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(L.of(context)!.ask_request_failed)));
    }
  }

  Widget _choice<T>(T value, Map<T, String> choices, void Function(T) onChosen) => DropdownButton<T>(
        value: value,
        underline: const SizedBox.shrink(),
        items: [for (final MapEntry(:key, value: label) in choices.entries) DropdownMenuItem(value: key, child: Text(label))],
        onChanged: (chosen) {
          if (chosen != null && chosen != value) onChosen(chosen);
        },
      );

  @override
  Widget build(BuildContext context) {
    final settings = _settings;
    if (settings == null) return const SizedBox.shrink();
    final l = L.of(context)!;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ListTile(
          leading: const Icon(PhosphorIconsRegular.clockCounterClockwise),
          title: Text(l.recap_title),
          subtitle: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [Text(l.recap_setting_description), AskRemoteNotice(text: l.recap_remote_notice)],
          ),
        ),
        Padding(
          padding: const EdgeInsetsDirectional.only(start: 56, end: 16),
          child: _choice(
            settings.mode,
            {'off': l.recap_mode_off, 'ask': l.recap_mode_ask, 'auto': l.recap_mode_auto},
            (mode) => _set((mode: mode, days: settings.days)),
          ),
        ),
        if (settings.mode != 'off')
          ListTile(
            contentPadding: const EdgeInsetsDirectional.only(start: 56, end: 16),
            title: Text(l.recap_after),
            subtitle: Text(l.recap_after_description),
            trailing: _choice(
              settings.days,
              {1: l.recap_after_1, 3: l.recap_after_3, 7: l.recap_after_7, 14: l.recap_after_14},
              (days) => _set((mode: settings.mode, days: days)),
            ),
          ),
      ],
    );
  }
}
