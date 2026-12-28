// What a plugin says about itself: its settings, actions and status, and the extra controls of
// its devices. It only describes them; the app draws them. Entries that this version doesn't
// know, or that are malformed, are left out.
import 'package:flutter/foundation.dart';

String? _text(Object? v) => v is String && v.trim().isNotEmpty ? v.trim() : null;

double? _number(Object? v) => v is num && v.isFinite ? v.toDouble() : null;

List<T> _each<T extends Object>(Object? list, T? Function(Map<dynamic, dynamic>) read) =>
    [for (final item in list is List ? list : const []) if (item is Map) ?read(item)];

/// A number the way people write it, whole when it is.
String plainNumber(num v) {
  if (v == v.roundToDouble()) return v.toStringAsFixed(0);
  return v.toStringAsFixed(4).replaceFirst(RegExp(r'0+$'), '');
}

/// [v] as JSON should have it: an integer when it's whole.
num jsonNumber(double v) => v == v.roundToDouble() ? v.round() : v;

typedef PluginOption = ({String value, String label});

List<PluginOption> _options(Object? list) => _each(list, (o) {
      final value = o['value'];
      return value is String ? (value: value, label: _text(o['label']) ?? value) : null;
    });

/// A plugin the user made on the web, whether or not it describes itself.
@immutable
class PluginEntry {
  final int id;
  final String name;
  final DateTime? lastSeen;

  const PluginEntry({required this.id, required this.name, this.lastSeen});

  static PluginEntry? fromJson(Map<dynamic, dynamic> json) {
    final id = json['id'], seen = json['last_seen'];
    if (id is! int) return null;
    return PluginEntry(
      id: id,
      name: _text(json['name']) ?? '$id',
      lastSeen: seen is String ? DateTime.tryParse(seen)?.toLocal() : null,
    );
  }

  static List<PluginEntry> listFromJson(Object? json) => _each(json, fromJson);
}

/// Where an action is offered.
enum PluginPlace { settings, episode, podcast }

@immutable
class PluginAction {
  final String id;
  final String label;
  final String icon;
  final Set<PluginPlace> places;

  /// What to ask before doing it.
  final String? confirm;

  const PluginAction({required this.id, required this.label, this.icon = '', this.places = const {}, this.confirm});

  static PluginAction? fromJson(Map<dynamic, dynamic> json) {
    final id = json['id'], label = _text(json['label']);
    if (id is! String || id.isEmpty || label == null) return null;
    final places = json['places'];
    return PluginAction(
      id: id,
      label: label,
      icon: _text(json['icon']) ?? '',
      places: {
        if (places is List)
          for (final place in PluginPlace.values)
            if (places.contains(place.name)) place,
      },
      confirm: _text(json['confirm']),
    );
  }
}

enum PluginState { ok, warning, error }

/// A plugin that describes itself.
@immutable
class PluginInterface {
  final int id;
  final String name;
  final String? description;
  final bool connected;
  final PluginState? state;
  final String? statusText;
  final bool hasSettings;
  final List<PluginAction> actions;

  const PluginInterface({
    required this.id,
    required this.name,
    this.description,
    this.connected = false,
    this.state,
    this.statusText,
    this.hasSettings = false,
    this.actions = const [],
  });

  static PluginInterface? fromJson(Map<dynamic, dynamic> json) {
    final id = json['id'];
    if (id is! int) return null;
    final status = json['status'];
    final text = status is Map ? _text(status['text']) : null;
    return PluginInterface(
      id: id,
      name: _text(json['name']) ?? '$id',
      description: _text(json['description']),
      connected: json['connected'] == true,
      state: text == null ? null : PluginState.values.asNameMap()[(status as Map)['state']] ?? PluginState.ok,
      statusText: text,
      hasSettings: json['has_settings'] == true,
      actions: _each(json['actions'], PluginAction.fromJson),
    );
  }

  static List<PluginInterface> listFromJson(Object? json) => _each(json, fromJson);

  List<PluginAction> actionsAt(PluginPlace place) => [
        for (final a in actions)
          if (a.places.contains(place)) a,
      ];
}

/// What an action is done to.
@immutable
class PluginTarget {
  final PluginPlace place;
  final int? id;
  final bool isYoutube;

  const PluginTarget.settings()
      : place = PluginPlace.settings,
        id = null,
        isYoutube = false;
  const PluginTarget.episode(int this.id, {required this.isYoutube}) : place = PluginPlace.episode;
  const PluginTarget.podcast(int this.id)
      : place = PluginPlace.podcast,
        isYoutube = false;

  Map<String, Object?> toJson() => {
        'kind': place.name,
        ...switch (place) {
          PluginPlace.settings => const {},
          PluginPlace.episode => {'episode_id': id, 'is_youtube': isYoutube},
          PluginPlace.podcast => {'podcast_id': id},
        },
      };
}

enum PluginSettingType { text, secret, number, toggle, select }

@immutable
class PluginSetting {
  final String key;
  final PluginSettingType type;
  final String label;
  final String? help;
  final String? placeholder;
  final bool required;
  final double? min;
  final double? max;
  final List<PluginOption> options;

  /// A String, double or bool; never for a secret.
  final Object? value;

  /// There is a secret stored.
  final bool isSet;

  const PluginSetting({
    required this.key,
    required this.type,
    required this.label,
    this.help,
    this.placeholder,
    this.required = false,
    this.min,
    this.max,
    this.options = const [],
    this.value,
    this.isSet = false,
  });

  static PluginSetting? fromJson(Map<dynamic, dynamic> json) {
    final key = json['key'];
    final type = PluginSettingType.values.asNameMap()[json['type']];
    if (key is! String || key.isEmpty || type == null) return null;
    final options = _options(json['options']);
    if (type == PluginSettingType.select && options.isEmpty) return null;
    final given = json['value'] ?? json['default'];
    return PluginSetting(
      key: key,
      type: type,
      label: _text(json['label']) ?? key,
      help: _text(json['help']),
      placeholder: _text(json['placeholder']),
      required: json['required'] == true,
      min: _number(json['min']),
      max: _number(json['max']),
      options: options,
      value: switch (type) {
        PluginSettingType.secret => null,
        PluginSettingType.text => given is String ? given : null,
        PluginSettingType.number => _number(given),
        PluginSettingType.toggle => given == true,
        PluginSettingType.select => options.any((o) => o.value == given) ? given : null,
      },
      isSet: json['is_set'] == true,
    );
  }

  static List<PluginSetting> listFromJson(Object? json) => _each(json, fromJson);
}

enum DeviceControlType { select, toggle, slider, multiSelect, button }

/// A control of a device beyond playback, such as its input or a night mode.
@immutable
class DeviceControl {
  final String id;
  final DeviceControlType type;
  final String label;
  final String icon;
  final double min;
  final double max;
  final double? step;
  final List<PluginOption> options;

  /// A String, bool, double or `List<String>` by [type]; null when the device didn't say.
  final Object? value;

  const DeviceControl({
    required this.id,
    required this.type,
    required this.label,
    this.icon = '',
    this.min = 0,
    this.max = 0,
    this.step,
    this.options = const [],
    this.value,
  });

  static const _types = {
    'select': DeviceControlType.select,
    'toggle': DeviceControlType.toggle,
    'slider': DeviceControlType.slider,
    'multi_select': DeviceControlType.multiSelect,
    'button': DeviceControlType.button,
  };

  static DeviceControl? fromJson(Map<dynamic, dynamic> json) {
    final id = json['id'], type = _types[json['type']], label = _text(json['label']);
    if (id is! String || id.isEmpty || type == null || label == null) return null;
    final min = _number(json['min']), max = _number(json['max']), step = _number(json['step']);
    if (type == DeviceControlType.slider && (min == null || max == null || min >= max)) return null;
    final options = _options(json['options']);
    if (options.isEmpty && (type == DeviceControlType.select || type == DeviceControlType.multiSelect)) return null;
    return DeviceControl(
      id: id,
      type: type,
      label: label,
      icon: _text(json['icon']) ?? '',
      min: min ?? 0,
      max: max ?? 0,
      step: step != null && step > 0 ? step : null,
      options: options,
      value: _valueOf(type, json['value'], options),
    );
  }

  static Object? _valueOf(DeviceControlType type, Object? value, List<PluginOption> options) => switch (type) {
        DeviceControlType.select => options.any((o) => o.value == value) ? value : null,
        DeviceControlType.toggle => value is bool ? value : null,
        DeviceControlType.slider => _number(value),
        DeviceControlType.multiSelect =>
          value is List ? [for (final o in options) if (value.contains(o.value)) o.value] : null,
        DeviceControlType.button => null,
      };

  /// One of each id.
  static List<DeviceControl> listFromJson(Object? json) {
    final seen = <String>{};
    return _each(json, (c) {
      final control = fromJson(c);
      return control != null && seen.add(control.id) ? control : null;
    });
  }

  /// [v] on the nearest step.
  double onStep(double v) {
    final step = this.step;
    if (step == null) return v.clamp(min, max).toDouble();
    // Without what adding up decimals leaves behind.
    final at = double.parse((min + ((v - min) / step).round() * step).toStringAsFixed(6));
    return at.clamp(min, max).toDouble();
  }
}
