// A form drawn from what a plugin says its settings are. A stored secret is only known to exist:
// it can be replaced or cleared, not seen.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

/// A setting while it's edited.
class _Entry {
  final PluginSetting setting;
  final key = GlobalKey();

  /// For what's typed.
  late final TextEditingController text = TextEditingController(text: _stored);

  /// For a toggle or select.
  late Object? choice = setting.value;

  /// A stored secret is about to be replaced, or removed.
  bool replacing = false, clearing = false;

  /// What was typed in a secret is readable.
  bool visible = false;
  String? error;

  _Entry(this.setting);

  bool get isTyped => switch (setting.type) {
        PluginSettingType.text || PluginSettingType.secret || PluginSettingType.number => true,
        PluginSettingType.toggle || PluginSettingType.select => false,
      };

  String get _stored => switch (setting.value) {
        final String s => s,
        final double n => plainNumber(n),
        _ => '',
      };

  bool get changed => switch (setting.type) {
        PluginSettingType.secret => clearing || text.text.isNotEmpty,
        PluginSettingType.text => text.text != _stored,
        PluginSettingType.number => text.text.trim() != _stored,
        PluginSettingType.toggle || PluginSettingType.select => choice != setting.value,
      };

  double? get _number {
    final n = double.tryParse(text.text.trim().replaceAll(',', '.'));
    return n != null && n.isFinite ? n : null;
  }

  /// What to store; null clears it. An emptied text stays empty, also when it has a default.
  Object? get value => switch (setting.type) {
        PluginSettingType.text => text.text,
        PluginSettingType.secret => text.text.isEmpty ? null : text.text,
        PluginSettingType.number => _number == null ? null : jsonNumber(_number!),
        PluginSettingType.toggle || PluginSettingType.select => choice,
      };

  /// The code of what's wrong, as the server would give it.
  String? get problem {
    final typed = text.text;
    final empty = switch (setting.type) {
      PluginSettingType.secret => typed.isEmpty && (clearing || replacing || !setting.isSet),
      PluginSettingType.text || PluginSettingType.number => typed.trim().isEmpty,
      PluginSettingType.toggle => false,
      PluginSettingType.select => choice == null,
    };
    if (empty) return setting.required ? 'required' : null;
    if (setting.type == PluginSettingType.number) {
      final n = _number;
      if (n == null) return 'invalid';
      if (n < (setting.min ?? n) || n > (setting.max ?? n)) return 'out_of_range';
    }
    return isTyped && typed.runes.length > 2000 ? 'too_long' : null;
  }
}

class PluginSettingsForm extends StatefulWidget {
  final int pluginId;
  final String pluginName;

  const PluginSettingsForm({super.key, required this.pluginId, required this.pluginName});

  @override
  State<PluginSettingsForm> createState() => PluginSettingsFormState();
}

class PluginSettingsFormState extends State<PluginSettingsForm> {
  List<_Entry>? _entries;
  bool _failed = false;
  bool _saving = false;

  /// Something isn't saved.
  bool get changed => _entries?.any((e) => e.changed) ?? false;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _forget(_entries);
    super.dispose();
  }

  void _forget(List<_Entry>? entries) {
    for (final e in entries ?? const <_Entry>[]) {
      e.text.dispose();
    }
  }

  void _show(List<PluginSetting> settings) {
    final old = _entries;
    setState(() {
      _entries = [for (final s in settings) _Entry(s)];
      _failed = false;
      _saving = false;
    });
    // Its fields are still on screen until the next frame.
    WidgetsBinding.instance.addPostFrameCallback((_) => _forget(old));
  }

  Future<void> _load() async {
    try {
      final settings = await PluginService.instance.settings(widget.pluginId);
      if (mounted) _show(settings);
    } catch (_) {
      if (mounted) setState(() => _failed = true);
    }
  }

  void _say(String text) => ScaffoldMessenger.of(context)
    ..clearSnackBars()
    ..showSnackBar(SnackBar(content: Text(text)));

  Future<void> _save() async {
    final l = L.of(context)!;
    final entries = _entries!;
    FocusScope.of(context).unfocus();
    setState(() {
      for (final e in entries) {
        e.error = e.problem;
      }
    });
    if (_showFirstError()) return;
    setState(() => _saving = true);
    try {
      final settings = await PluginService.instance
          .saveSettings(widget.pluginId, {for (final e in entries) if (e.changed) e.setting.key: e.value});
      if (!mounted) return;
      _show(settings);
      _say(l.plugin_settings_saved);
    } on PluginException catch (failure) {
      if (!mounted) return;
      setState(() {
        _saving = false;
        for (final e in entries) {
          e.error = failure.fields[e.setting.key];
        }
      });
      if (!_showFirstError()) _say(l.plugin_settings_failed);
    }
  }

  bool _showFirstError() {
    final first = _entries!.where((e) => e.error != null).firstOrNull;
    if (first == null) return false;
    _say(L.of(context)!.plugin_settings_check);
    final at = first.key.currentContext;
    if (at != null) {
      unawaited(Scrollable.ensureVisible(at, alignment: 0.2, duration: const Duration(milliseconds: 250)));
    }
    return true;
  }

  String? _errorText(AppLocalizations l, _Entry e) => switch (e.error) {
        null => null,
        'required' => l.plugin_field_required,
        'too_long' => l.plugin_field_too_long,
        'out_of_range' => _range(l, e.setting) ?? l.plugin_field_out_of_range,
        _ => l.plugin_field_invalid,
      };

  String? _range(AppLocalizations l, PluginSetting s) => switch ((s.min, s.max)) {
        (final min?, final max?) => l.plugin_field_between(plainNumber(min), plainNumber(max)),
        (final min?, null) => l.plugin_field_at_least(plainNumber(min)),
        (null, final max?) => l.plugin_field_at_most(plainNumber(max)),
        _ => null,
      };

  void _edit(_Entry e, VoidCallback change) => setState(() {
        change();
        e.error = null;
      });

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final entries = _entries;
    if (entries == null) {
      return _failed
          ? Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                children: [
                  Text(l.plugin_settings_load_failed, textAlign: TextAlign.center),
                  const SizedBox(height: 12),
                  FilledButton.tonal(
                    onPressed: () {
                      setState(() => _failed = false);
                      unawaited(_load());
                    },
                    child: Text(l.retry),
                  ),
                ],
              ),
            )
          : const Padding(padding: EdgeInsets.all(24), child: Center(child: CircularProgressIndicator()));
    }
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 1),
                child: Icon(PhosphorIconsRegular.info, size: 16, color: theme.textTheme.bodySmall?.color),
              ),
              const SizedBox(width: 8),
              Expanded(child: Text(l.plugin_settings_notice(widget.pluginName), style: theme.textTheme.bodySmall)),
            ],
          ),
          for (final e in entries) Padding(key: e.key, padding: const EdgeInsets.only(top: 20), child: _field(context, e)),
          const SizedBox(height: 20),
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: ElevatedButton(
              onPressed: _saving || !changed ? null : _save,
              child: _saving
                  ? const SizedBox.square(dimension: 18, child: CircularProgressIndicator(strokeWidth: 2))
                  : Text(l.save),
            ),
          ),
        ],
      ),
    );
  }

  Widget _field(BuildContext context, _Entry e) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final s = e.setting;
    final error = _errorText(l, e);
    if (s.type == PluginSettingType.toggle) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          SwitchListTile.adaptive(
            contentPadding: EdgeInsets.zero,
            title: Text(s.label),
            subtitle: s.help == null ? null : Text(s.help!),
            value: e.choice == true,
            onChanged: _saving ? null : (on) => _edit(e, () => e.choice = on),
          ),
          if (error != null) _errorLine(theme, error),
        ],
      );
    }
    // Unless the error says it.
    final range = s.type == PluginSettingType.number && e.error != 'out_of_range' ? _range(l, s) : null;
    final help = [?s.help, ?range].join('\n');
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // The input has the label for screen readers.
        ExcludeSemantics(
          child: Padding(
            padding: const EdgeInsets.only(bottom: 6),
            child: Text(s.required ? l.plugin_required_label(s.label) : s.label, style: theme.textTheme.titleSmall),
          ),
        ),
        _input(context, e, error),
        if (help.isNotEmpty)
          Padding(padding: const EdgeInsets.fromLTRB(4, 6, 4, 0), child: Text(help, style: theme.textTheme.bodySmall)),
      ],
    );
  }

  Widget _errorLine(ThemeData theme, String text) =>
      Text(text, style: theme.textTheme.bodySmall!.copyWith(color: theme.colorScheme.error));

  Widget _input(BuildContext context, _Entry e, String? error) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final s = e.setting;
    final label = s.required ? l.plugin_required_label(s.label) : s.label;

    if (s.type == PluginSettingType.select) {
      return Semantics(
        label: label,
        child: InputDecorator(
          decoration: InputDecoration(
            errorText: error,
            errorMaxLines: 3,
            contentPadding: const EdgeInsets.symmetric(horizontal: 16),
          ),
          child: DropdownButtonHideUnderline(
            child: DropdownButton<String?>(
              isExpanded: true,
              value: e.choice as String?,
              hint: Text(l.plugin_choose),
              items: [
                if (!s.required && s.value != null) DropdownMenuItem(child: Text(l.plugin_choose_nothing)),
                for (final o in s.options)
                  DropdownMenuItem(value: o.value, child: Text(o.label, overflow: TextOverflow.ellipsis)),
              ],
              onChanged: _saving ? null : (v) => _edit(e, () => e.choice = v),
            ),
          ),
        ),
      );
    }

    final secret = s.type == PluginSettingType.secret;
    if (secret && s.isSet && !e.replacing) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(e.clearing ? PhosphorIconsRegular.trash : PhosphorIconsRegular.lockSimple, size: 18),
              const SizedBox(width: 8),
              Expanded(child: Text(e.clearing ? l.plugin_secret_cleared : l.plugin_secret_set)),
            ],
          ),
          if (error != null) Padding(padding: const EdgeInsets.only(top: 4), child: _errorLine(theme, error)),
          Wrap(
            spacing: 4,
            children: [
              if (e.clearing)
                _small(l.plugin_secret_keep, s, () => _edit(e, () => e.clearing = false))
              else ...[
                _small(l.plugin_secret_replace, s, () => _edit(e, () => e.replacing = true)),
                if (!s.required) _small(l.plugin_secret_clear, s, () => _edit(e, () => e.clearing = true)),
              ],
            ],
          ),
        ],
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Semantics(
          label: label,
          child: TextField(
            controller: e.text,
            enabled: !_saving,
            autofocus: e.replacing,
            obscureText: secret && !e.visible,
            autocorrect: false,
            enableSuggestions: !secret,
            keyboardType: switch (s.type) {
              PluginSettingType.number => const TextInputType.numberWithOptions(decimal: true, signed: true),
              PluginSettingType.secret => TextInputType.visiblePassword,
              _ => TextInputType.text,
            },
            decoration: InputDecoration(
              hintText: s.placeholder,
              errorText: error,
              errorMaxLines: 3,
              suffixIcon: !secret
                  ? null
                  : IconButton(
                      tooltip: e.visible ? l.plugin_secret_hide : l.plugin_secret_show,
                      icon: Icon(e.visible ? PhosphorIconsRegular.eyeSlash : PhosphorIconsRegular.eye, size: 20),
                      onPressed: () => setState(() => e.visible = !e.visible),
                    ),
            ),
            onChanged: (_) => _edit(e, () {}),
          ),
        ),
        if (e.replacing)
          _small(l.plugin_secret_keep, s, () => _edit(e, () {
                e.replacing = e.visible = false;
                e.text.clear();
              })),
      ],
    );
  }

  Widget _small(String text, PluginSetting s, VoidCallback onPressed) => TextButton(
        style: accentTextButton(context),
        onPressed: _saving ? null : onPressed,
        child: Text(text, semanticsLabel: '$text: ${s.label}'),
      );
}
