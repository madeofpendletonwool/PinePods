// The controls a plugin's device has beyond playback: its input, a night mode, tone and so on.
// A change shows at once, and is taken back when the device didn't do it.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/plugin_actions.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

class DeviceControls extends StatefulWidget {
  /// More than this and one are folded away.
  static const shown = 3;

  final NowPlayingService service;
  final NowPlayingDevice device;

  const DeviceControls({super.key, required this.service, required this.device});

  @override
  State<DeviceControls> createState() => _DeviceControlsState();
}

class _DeviceControlsState extends State<DeviceControls> {
  /// How long to show what was asked for after the device agreed but before it says so itself.
  static const _keepFor = Duration(seconds: 3);

  bool _open = false;

  /// What was picked here and the device hasn't reported yet.
  final Map<String, Object> _picked = {};

  /// The command under way for each control; an earlier one's answer no longer matters.
  final Map<String, int> _asked = {};
  final Map<String, Timer> _forget = {};
  int _commands = 0;

  @override
  void didUpdateWidget(DeviceControls old) {
    super.didUpdateWidget(old);
    final before = {for (final c in old.device.controls) c.id: _comparable(c.value)};
    for (final control in widget.device.controls) {
      if (!_asked.containsKey(control.id) && before[control.id] != _comparable(control.value)) _drop(control.id);
    }
  }

  @override
  void dispose() {
    for (final timer in _forget.values) {
      timer.cancel();
    }
    super.dispose();
  }

  static Object? _comparable(Object? value) => value is List ? value.join('\n') : value;

  void _drop(String id) {
    _picked.remove(id);
    _forget.remove(id)?.cancel();
  }

  Object? _value(DeviceControl control) => _picked[control.id] ?? control.value;

  Future<void> _set(DeviceControl control, Object value) async {
    final id = control.id, command = ++_commands;
    _forget.remove(id)?.cancel();
    setState(() {
      _picked[id] = value;
      _asked[id] = command;
    });
    final error = await widget.service.setControl(widget.device, id, value is double ? jsonNumber(value) : value);
    if (!mounted || _asked[id] != command) return;
    _asked.remove(id);
    if (error != null) {
      setState(() => _drop(id));
      return;
    }
    _forget[id] = Timer(_keepFor, () => setState(() => _drop(id)));
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final controls = widget.device.controls;
    final hidden = controls.length - DeviceControls.shown;
    final foldable = hidden > 1;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final control in foldable && !_open ? controls.take(DeviceControls.shown) : controls)
          KeyedSubtree(key: ValueKey(control.id), child: _control(context, control)),
        if (foldable)
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: TextButton.icon(
              style: accentTextButton(context),
              icon: Icon(_open ? PhosphorIconsRegular.caretUp : PhosphorIconsRegular.caretDown, size: 16),
              label: Text(_open ? l.device_controls_less : l.device_controls_more(hidden)),
              onPressed: () => setState(() => _open = !_open),
            ),
          ),
      ],
    );
  }

  Widget _control(BuildContext context, DeviceControl control) {
    final l = L.of(context)!;
    final value = _value(control);
    switch (control.type) {
      case DeviceControlType.toggle:
        void set(bool on) => unawaited(_set(control, on));
        return MergeSemantics(
          child: _Row(
            control: control,
            onTap: () => set(value != true),
            trailing: Switch.adaptive(value: value == true, onChanged: set),
          ),
        );
      case DeviceControlType.button:
        return Align(
          alignment: AlignmentDirectional.centerStart,
          child: Padding(
            padding: const EdgeInsets.symmetric(vertical: 4),
            child: OutlinedButton.icon(
              icon: control.icon.isEmpty ? null : Icon(pluginIcon(control.icon), size: 18),
              label: Text(control.label, maxLines: 1, overflow: TextOverflow.ellipsis),
              onPressed: () => unawaited(widget.service.setControl(widget.device, control.id)),
            ),
          ),
        );
      case DeviceControlType.slider:
        return _Slider(
          control: control,
          value: value as double?,
          onChanged: (v) => unawaited(_set(control, v)),
        );
      case DeviceControlType.select:
        final chosen = control.options.where((o) => o.value == value).firstOrNull?.label;
        return PopupMenuButton<String>(
          tooltip: control.label,
          initialValue: value as String?,
          onSelected: (v) => unawaited(_set(control, v)),
          itemBuilder: (_) => [
            for (final o in control.options) PopupMenuItem(value: o.value, child: Text(o.label)),
          ],
          child: _Row(control: control, trailing: _Chosen(chosen ?? l.plugin_choose)),
        );
      case DeviceControlType.multiSelect:
        final chosen = value as List<String>? ?? const [];
        final labels = [for (final o in control.options) if (chosen.contains(o.value)) o.label];
        return Semantics(
          button: true,
          child: _Row(
            control: control,
            onTap: () => _chooseMany(context, control, chosen),
            trailing: _Chosen(labels.isEmpty ? l.plugin_choose_nothing : labels.join(', ')),
          ),
        );
    }
  }

  Future<void> _chooseMany(BuildContext context, DeviceControl control, List<String> chosen) async {
    final l = L.of(context)!;
    final picked = {...chosen};
    final result = await showDialog<bool>(
      context: context,
      builder: (context) => StatefulBuilder(
        builder: (context, setState) => AlertDialog(
          title: Text(control.label),
          contentPadding: const EdgeInsets.symmetric(vertical: 12),
          content: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (final o in control.options)
                  CheckboxListTile(
                    contentPadding: const EdgeInsets.symmetric(horizontal: 24),
                    title: Text(o.label),
                    value: picked.contains(o.value),
                    onChanged: (on) => setState(() => on == true ? picked.add(o.value) : picked.remove(o.value)),
                  ),
              ],
            ),
          ),
          actions: [
            TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
            TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, true), child: Text(l.done)),
          ],
        ),
      ),
    );
    if (result != true || !mounted) return;
    final values = [for (final o in control.options) if (picked.contains(o.value)) o.value];
    if (values.join('\n') != chosen.join('\n')) unawaited(_set(control, values));
  }
}

class _Row extends StatelessWidget {
  final DeviceControl control;
  final Widget trailing;
  final VoidCallback? onTap;

  const _Row({required this.control, required this.trailing, this.onTap});

  @override
  Widget build(BuildContext context) => InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(8),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 44),
          child: Row(
            children: [
              SizedBox.square(
                dimension: 18,
                child: control.icon.isEmpty ? null : Icon(pluginIcon(control.icon), size: 18),
              ),
              const SizedBox(width: 8),
              Expanded(child: Text(control.label, maxLines: 2, overflow: TextOverflow.ellipsis)),
              const SizedBox(width: 12),
              trailing,
            ],
          ),
        ),
      );
}

/// What's chosen, with a sign that it can be changed.
class _Chosen extends StatelessWidget {
  final String text;

  const _Chosen(this.text);

  @override
  Widget build(BuildContext context) => ConstrainedBox(
        constraints: BoxConstraints(maxWidth: MediaQuery.sizeOf(context).width * 0.45),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Flexible(
              child: Text(text,
                  maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(fontWeight: FontWeight.w600)),
            ),
            const SizedBox(width: 4),
            const Icon(PhosphorIconsRegular.caretDown, size: 14),
          ],
        ),
      );
}

class _Slider extends StatefulWidget {
  final DeviceControl control;
  final double? value;
  final ValueChanged<double> onChanged;

  const _Slider({required this.control, required this.value, required this.onChanged});

  @override
  State<_Slider> createState() => _SliderState();
}

class _SliderState extends State<_Slider> {
  /// While it's held.
  double? _held;

  @override
  Widget build(BuildContext context) {
    final control = widget.control;
    final value = _held ?? widget.value?.clamp(control.min, control.max).toDouble();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ExcludeSemantics(
          child: _Row(
            control: control,
            trailing: Text(value == null ? '–' : plainNumber(value), style: const TextStyle(fontWeight: FontWeight.w600)),
          ),
        ),
        Semantics(
          label: control.label,
          child: SliderTheme(
            data: SliderTheme.of(context).copyWith(
              trackHeight: 3,
              thumbShape: const RoundSliderThumbShape(enabledThumbRadius: 6),
              overlayShape: const RoundSliderOverlayShape(overlayRadius: 14),
            ),
            child: Slider(
              min: control.min,
              max: control.max,
              value: value ?? control.min,
              semanticFormatterCallback: (v) => plainNumber(control.onStep(v)),
              onChanged: (v) => setState(() => _held = control.onStep(v)),
              onChangeEnd: (v) {
                setState(() => _held = null);
                widget.onChanged(control.onStep(v));
              },
            ),
          ),
        ),
      ],
    );
  }
}
