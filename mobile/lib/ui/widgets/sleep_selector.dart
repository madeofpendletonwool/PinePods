// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'dart:async';

import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/widgets/slider_handle.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';

/// This widget allows the user to change the playback speed and toggle audio effects.
///
/// The two audio effects, trim silence and volume boost, are currently Android only.
class SleepSelectorWidget extends StatefulWidget {
  const SleepSelectorWidget({
    super.key,
  });

  @override
  State<SleepSelectorWidget> createState() => _SleepSelectorWidgetState();
}

class _SleepSelectorWidgetState extends State<SleepSelectorWidget> {
  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final settingsBloc = Provider.of<SettingsBloc>(context);
    var theme = Theme.of(context);

    return StreamBuilder<AppSettings>(
        stream: settingsBloc.settings,
        initialData: AppSettings.sensibleDefaults(),
        builder: (context, snapshot) {
          return Column(
            mainAxisAlignment: MainAxisAlignment.center,
            crossAxisAlignment: CrossAxisAlignment.center,
            mainAxisSize: MainAxisSize.min,
            children: [
              SizedBox(
                height: 48.0,
                width: 48.0,
                child: Center(
                  child: StreamBuilder<Sleep>(
                    stream: audioBloc.sleepStream,
                    initialData: Sleep(type: SleepType.none),
                    builder: (context, sleepSnapshot) {
                      var sl = '';

                      if (sleepSnapshot.hasData) {
                        var s = sleepSnapshot.data!;

                        switch(s.type) {
                          case SleepType.none:
                            sl = '';
                          case SleepType.time:
                            sl = '${L.of(context)!.now_playing_episode_time_remaining} ${SleepSlider.formatDuration(s.timeRemaining)}';
                          case SleepType.episode:
                            sl = '${L.of(context)!.semantic_current_value_label} ${L.of(context)!.sleep_episode_label}';
                          case SleepType.episodes:
                            sl = '${L.of(context)!.semantic_current_value_label} ${s.episodeCount} episodes';
                          case SleepType.chapter:
                            sl = '${L.of(context)!.semantic_current_value_label} ${L.of(context)!.sleep_chapter_label}';
                        }
                      }

                      return IconButton(
                        icon: sleepSnapshot.data?.type != SleepType.none ? Icon(
                          PhosphorIconsFill.moon,
                          semanticLabel: '${L.of(context)!.sleep_timer_label}. $sl',
                          size: 20.0,
                        ) : Icon(
                          PhosphorIconsRegular.moon,
                          semanticLabel: L.of(context)!.sleep_timer_label,
                          size: 20.0,
                        ),
                        onPressed: () {
                          showModalBottomSheet<void>(
                              isScrollControlled: true,
                              useSafeArea: true,
                              context: context,
                              backgroundColor: theme.secondaryHeaderColor,
                              barrierLabel: L.of(context)!.scrim_sleep_timer_selector,
                              shape: const RoundedRectangleBorder(
                                borderRadius: BorderRadius.only(
                                  topLeft: Radius.circular(16.0),
                                  topRight: Radius.circular(16.0),
                                ),
                              ),
                              builder: (context) {
                                return const SleepSlider();
                              });
                        },
                      );
                    }
                  ),
                ),
              ),
            ],
          );
        });
  }
}

class SleepSlider extends StatefulWidget {
  const SleepSlider({super.key});

  static String formatDuration(Duration duration) {
    String twoDigits(int n) {
      if (n >= 10) return '$n';
      return '0$n';
    }

    var twoDigitMinutes = twoDigits(duration.inMinutes.remainder(60).toInt());
    var twoDigitSeconds = twoDigits(duration.inSeconds.remainder(60).toInt());

    return '${twoDigits(duration.inHours)}:$twoDigitMinutes:$twoDigitSeconds';
  }

  @override
  State<SleepSlider> createState() => _SleepSliderState();
}

class _SleepSliderState extends State<SleepSlider> {
  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);

    return StreamBuilder<Sleep>(
        stream: audioBloc.sleepStream,
        initialData: Sleep(type: SleepType.none),
        builder: (context, snapshot) {
          var s = snapshot.data;

          return Column(
              mainAxisSize: MainAxisSize.min,
              mainAxisAlignment: MainAxisAlignment.start,
              crossAxisAlignment: CrossAxisAlignment.center,
              children: <Widget>[
                const SliderHandle(),
                Padding(
                  padding: const EdgeInsets.only(top: 8.0, bottom: 8.0),
                  child: Semantics(
                    header: true,
                    child: Text(
                      L.of(context)!.sleep_timer_label,
                      style: Theme.of(context).textTheme.titleLarge,
                    ),
                  ),
                ),
                if (s != null && s.type == SleepType.none)
                  Text(
                    '(${L.of(context)!.sleep_off_label})',
                    semanticsLabel: '${L.of(context)!.semantic_current_value_label} ${L.of(context)!.sleep_off_label}',
                    style: Theme.of(context).textTheme.bodyLarge,
                  ),
                if (s != null && s.type == SleepType.time)
                  Text(
                    '(${SleepSlider.formatDuration(s.timeRemaining)})',
                    semanticsLabel:
                        '${L.of(context)!.semantic_current_value_label} ${SleepSlider.formatDuration(s.timeRemaining)}',
                    style: Theme.of(context).textTheme.bodyLarge,
                  ),
                if (s != null && s.type == SleepType.episode)
                  Text(
                    '(${L.of(context)!.sleep_episode_label})',
                    semanticsLabel:
                        '${L.of(context)!.semantic_current_value_label} ${L.of(context)!.sleep_episode_label}',
                    style: Theme.of(context).textTheme.bodyLarge,
                  ),
                if (s != null && s.type == SleepType.chapter)
                  Text(
                    '(${L.of(context)!.sleep_chapter_label})',
                    semanticsLabel: '${L.of(context)!.semantic_current_value_label} ${L.of(context)!.sleep_chapter_label}',
                    style: Theme.of(context).textTheme.bodyLarge,
                  ),
                if (s != null && s.type == SleepType.episodes)
                  Text(
                    '(${s.episodeCount} episodes)',
                    semanticsLabel:
                        '${L.of(context)!.semantic_current_value_label} ${s.episodeCount} episodes',
                    style: Theme.of(context).textTheme.bodyLarge,
                  ),
                // Everything below the title scrolls when it doesn't fit.
                Flexible(
                  child: ListView(
                    shrinkWrap: true,
                    padding: EdgeInsets.fromLTRB(16.0, 0.0, 16.0, 16.0 + MediaQuery.paddingOf(context).bottom),
                    children: [
                      const KeepSleepTimerTile(),
                      const SleepFadeTile(),
                      if (Theme.of(context).platform == TargetPlatform.android) const ShakeToContinueTile(),
                      const SizedBox(height: 16.0),
                      SleepSelectorEntry(
                        sleep: Sleep(type: SleepType.none),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.time,
                          duration: const Duration(minutes: 5),
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.time,
                          duration: const Duration(minutes: 10),
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.time,
                          duration: const Duration(minutes: 15),
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.time,
                          duration: const Duration(minutes: 30),
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.time,
                          duration: const Duration(minutes: 45),
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.time,
                          duration: const Duration(minutes: 60),
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.episode,
                        ),
                        current: s,
                      ),
                      if (audioBloc.nowPlaying?.valueOrNull?.hasChapters ?? false) ...[
                        const Divider(),
                        SleepSelectorEntry(
                          sleep: Sleep(type: SleepType.chapter),
                          current: s,
                        ),
                      ],
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.episodes,
                          episodeCount: 2,
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.episodes,
                          episodeCount: 3,
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.episodes,
                          episodeCount: 4,
                        ),
                        current: s,
                      ),
                      const Divider(),
                      SleepSelectorEntry(
                        sleep: Sleep(
                          type: SleepType.episodes,
                          episodeCount: 5,
                        ),
                        current: s,
                      ),
                    ],
                  ),
                )
              ]);
        });
  }
}

class SleepSelectorEntry extends StatelessWidget {
  const SleepSelectorEntry({
    super.key,
    required this.sleep,
    required this.current,
  });

  final Sleep sleep;
  final Sleep? current;

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);

    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () {
        audioBloc.sleep(Sleep(
          type: sleep.type,
          duration: sleep.duration,
          episodeCount: sleep.episodeCount,
        ));

        Navigator.pop(context);
      },
      child: Padding(
        padding: const EdgeInsets.only(
          top: 4.0,
          bottom: 4.0,
        ),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.spaceBetween,
          mainAxisSize: MainAxisSize.max,
          children: [
            if (sleep.type == SleepType.none)
              Flexible(
                child: Text(
                  L.of(context)!.sleep_off_label,
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
              ),
            if (sleep.type == SleepType.time)
              Flexible(
                child: Text(
                  L.of(context)!.sleep_minute_label(sleep.duration.inMinutes.toString()),
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
              ),
            if (sleep.type == SleepType.episode)
              Flexible(
                child: Text(
                  L.of(context)!.sleep_episode_label,
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
              ),
            if (sleep.type == SleepType.episodes)
              Flexible(
                child: Text(
                  L.of(context)!.episodes_count(sleep.episodeCount),
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
              ),
            if (sleep.type == SleepType.chapter)
              Flexible(
                child: Text(
                  L.of(context)!.sleep_chapter_label,
                  style: Theme.of(context).textTheme.bodyLarge,
                ),
              ),
            if (sleep == current)
              const Icon(
                PhosphorIconsRegular.check,
                size: 18.0,
              ),
          ],
        ),
      ),
    );
  }
}

/// "Keep sleep timer on" (off unless turned on) and the time of day it
/// applies in.
class KeepSleepTimerTile extends StatelessWidget {
  const KeepSleepTimerTile({super.key});

  static String _time(BuildContext context, int minutes) =>
      TimeOfDay(hour: minutes ~/ 60, minute: minutes % 60).format(context);

  Future<void> _pickWindow(BuildContext context, SettingsBloc settingsBloc, SleepWindow? current) async {
    final l = L.of(context)!;
    final from = await showTimePicker(
      context: context,
      helpText: l.sleep_keep_on_window_start,
      initialTime: TimeOfDay(hour: (current?.from ?? 22 * 60) ~/ 60, minute: (current?.from ?? 0) % 60),
    );
    if (from == null || !context.mounted) return;
    final to = await showTimePicker(
      context: context,
      helpText: l.sleep_keep_on_window_end,
      initialTime: TimeOfDay(hour: (current?.to ?? 6 * 60) ~/ 60, minute: (current?.to ?? 0) % 60),
    );
    if (to == null) return;
    final window = SleepWindow(from.hour * 60 + from.minute, to.hour * 60 + to.minute);
    settingsBloc.setSleepTimerWindow(window.from == window.to ? '' : window.encode());
  }

  @override
  Widget build(BuildContext context) {
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final l = L.of(context)!;

    return StreamBuilder<AppSettings>(
      stream: settingsBloc.settings,
      initialData: settingsBloc.currentSettings,
      builder: (context, snapshot) {
        final settings = snapshot.data!;
        final window = SleepWindow.decode(settings.sleepTimerWindow);

        return Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              title: Text(l.sleep_keep_on_label),
              subtitle: Text(l.sleep_keep_on_hint),
              value: settings.keepSleepTimer,
              onChanged: settingsBloc.setKeepSleepTimer,
            ),
            if (settings.keepSleepTimer)
              ListTile(
                contentPadding: EdgeInsets.zero,
                title: Text(l.sleep_keep_on_window_label),
                subtitle: Text(window == null
                    ? l.sleep_keep_on_any_time
                    : '${_time(context, window.from)} – ${_time(context, window.to)}'),
                onTap: () => _pickWindow(context, settingsBloc, window),
                trailing: window == null
                    ? null
                    : IconButton(
                        icon: const Icon(PhosphorIconsRegular.x),
                        tooltip: l.sleep_keep_on_window_clear,
                        onPressed: () => settingsBloc.setSleepTimerWindow(''),
                      ),
              ),
          ],
        );
      },
    );
  }
}

/// How long the volume goes down before a timed sleep pauses.
class SleepFadeTile extends StatefulWidget {
  const SleepFadeTile({super.key});

  @override
  State<SleepFadeTile> createState() => _SleepFadeTileState();
}

class _SleepFadeTileState extends State<SleepFadeTile> {
  late final _settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
  late int _seconds = _settingsBloc.currentSettings.sleepFadeSeconds;

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;

    return ConstrainedBox(
      constraints: const BoxConstraints(minHeight: 44.0),
      child: Row(
        children: [
          ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 120.0),
            child: Text(l.sleep_fade_label, style: Theme.of(context).textTheme.bodyLarge),
          ),
          Expanded(
            child: Slider(
              value: _seconds.toDouble(),
              min: minSleepFadeSeconds.toDouble(),
              max: maxSleepFadeSeconds.toDouble(),
              divisions: maxSleepFadeSeconds - minSleepFadeSeconds,
              semanticFormatterCallback: (value) => l.seconds_short(value.round()),
              onChanged: (value) => setState(() => _seconds = value.round()),
              onChangeEnd: (value) => _settingsBloc.setSleepFadeSeconds(value.round()),
            ),
          ),
          Text(l.seconds_short(_seconds)),
        ],
      ),
    );
  }
}

/// "Shake to continue" (off unless turned on) and what counts as a shake. While it is shown, a
/// shake only vibrates.
class ShakeToContinueTile extends StatefulWidget {
  const ShakeToContinueTile({super.key});

  @override
  State<ShakeToContinueTile> createState() => _ShakeToContinueTileState();
}

class _ShakeToContinueTileState extends State<ShakeToContinueTile> {
  late final _audioBloc = Provider.of<AudioBloc>(context, listen: false);
  late final _settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
  late final Future<bool> _canShake = _audioBloc.canShake();
  StreamSubscription<(bool, ShakeSensitivity, bool)>? _changes;

  @override
  void initState() {
    super.initState();
    _changes = _settingsBloc.settings
        .map((s) => (s.shakeToContinue, s.shakeSensitivity, s.turnToContinue))
        .distinct()
        .listen((s) => _audioBloc.tryShake(s.$1));
  }

  @override
  void dispose() {
    _changes?.cancel();
    _audioBloc.tryShake(false);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final labels = {
      ShakeSensitivity.low: l.sleep_shake_low,
      ShakeSensitivity.medium: l.sleep_shake_medium,
      ShakeSensitivity.high: l.sleep_shake_high,
    };

    return FutureBuilder<bool>(
      future: _canShake,
      builder: (context, canShake) {
        if (canShake.data != true) return const SizedBox.shrink();
        return StreamBuilder<AppSettings>(
          stream: _settingsBloc.settings,
          initialData: _settingsBloc.currentSettings,
          builder: (context, snapshot) {
            final settings = snapshot.data!;
            return Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                // On one line, or two where that doesn't fit.
                Wrap(
                  spacing: 16.0,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    _SmallSwitch(
                      label: l.sleep_shake_label,
                      value: settings.shakeToContinue,
                      onChanged: _settingsBloc.setShakeToContinue,
                    ),
                    _SmallSwitch(
                      label: l.sleep_shake_turn_label,
                      value: settings.shakeToContinue && settings.turnToContinue,
                      onChanged: settings.shakeToContinue ? _settingsBloc.setTurnToContinue : null,
                    ),
                  ],
                ),
                if (settings.shakeToContinue) ...[
                  Semantics(
                    label: l.sleep_shake_sensitivity,
                    child: Wrap(
                      spacing: 8.0,
                      runSpacing: 8.0,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        for (final MapEntry(key: sensitivity, value: label) in labels.entries)
                          Semantics(
                            button: true,
                            selected: settings.shakeSensitivity == sensitivity,
                            child: FittedBox(
                              fit: BoxFit.scaleDown,
                              child: ConstrainedBox(
                                constraints: const BoxConstraints(minHeight: 38.0),
                                child: FilterPill(
                                  label: label,
                                  selected: settings.shakeSensitivity == sensitivity,
                                  onTap: () => _settingsBloc.setShakeSensitivity(sensitivity),
                                ),
                              ),
                            ),
                          ),
                        Text(l.sleep_shake_try, style: Theme.of(context).textTheme.bodySmall),
                      ],
                    ),
                  ),
                ],
              ],
            );
          },
        );
      },
    );
  }
}

/// A label with its switch right behind it, so that two fit on a line.
class _SmallSwitch extends StatelessWidget {
  const _SmallSwitch({required this.label, required this.value, required this.onChanged});

  final String label;
  final bool value;
  final ValueChanged<bool>? onChanged;

  @override
  Widget build(BuildContext context) {
    final onChanged = this.onChanged;
    final theme = Theme.of(context);

    return MergeSemantics(
      child: InkWell(
        onTap: onChanged == null ? null : () => onChanged(!value),
        child: ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 48.0),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Flexible(
                child: Text(
                  label,
                  style: theme.textTheme.bodyLarge!.copyWith(color: onChanged == null ? theme.disabledColor : null),
                ),
              ),
              Switch(
                value: value,
                onChanged: onChanged,
                materialTapTargetSize: MaterialTapTargetSize.shrinkWrap,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
