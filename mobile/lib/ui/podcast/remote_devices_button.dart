// Remote-devices control: an app-bar button that surfaces the user's other
// active devices and what each is playing, with advisory transport controls,
// "Play here" (pull) and "Send here" (push this device's playback), plus the
// "Play on device" picker used by the episode context menu. Commands are sent over the now-playing WebSocket; the target
// device applies them to its own local, authoritative player. Mirrors the web
// remote_devices.rs panel.

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/podcast/device_controls.dart';
import 'package:pinepods_mobile/l10n/L.dart';

String _fmtTime(double secs) {
  if (secs.isNaN || secs.isInfinite || secs < 0) return '00:00';
  final total = secs.round();
  final h = total ~/ 3600;
  final m = (total % 3600) ~/ 60;
  final s = total % 60;
  final mm = m.toString().padLeft(2, '0');
  final ss = s.toString().padLeft(2, '0');
  return h > 0 ? '$h:$mm:$ss' : '$mm:$ss';
}

/// Icon for a device row, from the free-form `device_type`.
IconData deviceIcon(String deviceType) {
  switch (deviceType.toLowerCase()) {
    case 'web':
      return PhosphorIconsRegular.globe;
    case 'ios':
    case 'android':
    case 'mobile':
      return PhosphorIconsRegular.deviceMobile;
    case 'firewood':
      return PhosphorIconsRegular.terminalWindow;
    case 'speaker':
      return PhosphorIconsRegular.speakerHifi;
    case 'tv':
      return PhosphorIconsRegular.television;
    default:
      return PhosphorIconsRegular.devices;
  }
}

String deviceLabel(NowPlayingDevice device) => device.deviceName.isNotEmpty
    ? device.deviceName
    : (device.deviceType.isNotEmpty ? device.deviceType : L.current.device);

/// "Play on ▸": pick another device and start [episodeId] there (it resumes
/// from the server-stored position). No-op when the service isn't available.
Future<void> showPlayOnDevicePicker(
  BuildContext context, {
  required int episodeId,
  required bool isYoutube,
}) async {
  final service = GlobalServices.nowPlayingService;
  if (service == null) return;
  final messenger = ScaffoldMessenger.maybeOf(context);
  final target = await showModalBottomSheet<NowPlayingDevice>(
    context: context,
    backgroundColor: Theme.of(context).scaffoldBackgroundColor,
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
    ),
    builder: (context) => SafeArea(
      child: ValueListenableBuilder<List<NowPlayingDevice>>(
        valueListenable: service.devices,
        builder: (context, deviceList, _) => _playOnList(context, deviceList),
      ),
    ),
  );
  if (target == null) return;
  final outcome = service.playOnDevice(target.deviceId, episodeId, isYoutube);
  _announce(messenger, L.current.playing_on_device(deviceLabel(target)), outcome);
}

/// Say what was asked for, and what went wrong if it did.
Future<void> _announce(ScaffoldMessengerState? messenger, String message, Future<String?> outcome) async {
  messenger?.showSnackBar(SnackBar(content: Text(message)));
  final error = await outcome;
  if (error == null) return;
  messenger?.hideCurrentSnackBar();
  messenger?.showSnackBar(SnackBar(content: Text(error)));
}

String _stateText(BuildContext context, NowPlayingDevice d) {
  final l = L.of(context)!;
  if (d.inUse) return l.device_in_use;
  if (d.episodeId == 0) return l.device_idle;
  return d.playing ? l.device_playing : l.device_paused;
}

/// The picker's rows: only devices that can start an episode.
Widget _playOnList(BuildContext context, List<NowPlayingDevice> deviceList) {
  final targets = deviceList.where((d) => d.supports('play_episode')).toList();
  return Column(
    mainAxisSize: MainAxisSize.min,
    children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(16, 16, 16, 8),
        child: Row(
          children: [
            const Icon(PhosphorIconsRegular.screencast),
            const SizedBox(width: 8),
            Text(L.of(context)!.play_on, style: Theme.of(context).textTheme.titleLarge),
          ],
        ),
      ),
      if (targets.isEmpty)
        Padding(
          padding: const EdgeInsets.all(24),
          child: Text(L.of(context)!.no_other_devices_online),
        ),
      for (final d in targets)
        ListTile(
          leading: Icon(deviceIcon(d.deviceType)),
          title: Text(deviceLabel(d)),
          subtitle: Text(d.playing && d.title.isNotEmpty
              ? L.of(context)!.device_playing_title(d.title)
              : _stateText(context, d)),
          onTap: () => Navigator.of(context).pop(d),
        ),
    ],
  );
}

/// App-bar action showing a devices icon with a badge for the number of other
/// online devices; tapping opens the device panel. Renders nothing (a zero-size
/// box) when the now-playing service isn't available, or — with
/// [hideWhenEmpty] — while no other device is online.
class RemoteDevicesButton extends StatelessWidget {
  const RemoteDevicesButton({super.key, this.color, this.hideWhenEmpty = false});

  final Color? color;
  final bool hideWhenEmpty;

  @override
  Widget build(BuildContext context) {
    final service = GlobalServices.nowPlayingService;
    if (service == null) return const SizedBox.shrink();

    return ValueListenableBuilder<List<NowPlayingDevice>>(
      valueListenable: service.devices,
      builder: (context, deviceList, _) {
        if (hideWhenEmpty && deviceList.isEmpty) return const SizedBox.shrink();
        final iconColor = color ?? Theme.of(context).primaryIconTheme.color;
        return Stack(
          alignment: Alignment.center,
          children: [
            IconButton(
              tooltip: L.of(context)!.other_devices,
              icon: Icon(PhosphorIconsRegular.devices, color: iconColor),
              onPressed: () => showRemoteDevices(context),
            ),
            if (deviceList.isNotEmpty)
              Positioned(
                top: 8,
                right: 8,
                child: Container(
                  padding: const EdgeInsets.all(2),
                  constraints: const BoxConstraints(
                    minWidth: 16,
                    minHeight: 16,
                  ),
                  decoration: BoxDecoration(
                    color: Theme.of(context).colorScheme.primary,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  child: Text(
                    '${deviceList.length}',
                    style: const TextStyle(
                      color: Colors.white,
                      fontSize: 10,
                      fontWeight: FontWeight.bold,
                    ),
                    textAlign: TextAlign.center,
                  ),
                ),
              ),
          ],
        );
      },
    );
  }
}

/// Open the device panel.
void showRemoteDevices(BuildContext context) {
  final service = GlobalServices.nowPlayingService;
  if (service == null) return;
  showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    useRootNavigator: true,
    backgroundColor: Theme.of(context).scaffoldBackgroundColor,
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
    ),
    builder: (context) => _RemoteDevicesSheet(service: service),
  );
}

class _RemoteDevicesSheet extends StatelessWidget {
  const _RemoteDevicesSheet({required this.service});

  final NowPlayingService service;

  @override
  Widget build(BuildContext context) {
    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 12),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: Row(
                children: [
                  const Icon(PhosphorIconsRegular.devices),
                  const SizedBox(width: 8),
                  Text(
                    L.of(context)!.other_devices,
                    style: Theme.of(context).textTheme.titleLarge,
                  ),
                ],
              ),
            ),
            ValueListenableBuilder<String?>(
              valueListenable: service.lastCommandError,
              builder: (context, error, _) {
                if (error == null) return const SizedBox(height: 8);
                return Padding(
                  padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
                  child: Text(
                    error,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                );
              },
            ),
            Flexible(
              child: ValueListenableBuilder<List<NowPlayingDevice>>(
                valueListenable: service.devices,
                builder: (context, deviceList, _) {
                  if (deviceList.isEmpty) {
                    return Padding(
                      padding: const EdgeInsets.all(24),
                      child: Text(
                        L.of(context)!.no_other_devices_online,
                        textAlign: TextAlign.center,
                      ),
                    );
                  }
                  return ListView.separated(
                    shrinkWrap: true,
                    padding: const EdgeInsets.symmetric(vertical: 4),
                    itemCount: deviceList.length,
                    separatorBuilder: (_, _) => const Divider(height: 1),
                    itemBuilder: (context, index) =>
                        _DeviceRow(key: ValueKey(deviceList[index].deviceId), service: service, device: deviceList[index]),
                  );
                },
              ),
            ),
            if (defaultTargetPlatform == TargetPlatform.iOS) ...const [Divider(height: 1), _AirPlayRow()],
          ],
        ),
      ),
    );
  }
}

/// iOS's own picker for AirPlay speakers, as a row among the devices.
class _AirPlayRow extends StatelessWidget {
  const _AirPlayRow();

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return Stack(
      children: [
        ExcludeSemantics(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
            child: Row(
              children: [
                const Icon(PhosphorIconsRegular.airplay, size: 18),
                const SizedBox(width: 8),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(l.device_airplay, style: const TextStyle(fontWeight: FontWeight.bold)),
                      Text(l.device_airplay_desc, style: Theme.of(context).textTheme.bodySmall),
                    ],
                  ),
                ),
                const Icon(PhosphorIconsRegular.caretRight, size: 18),
              ],
            ),
          ),
        ),
        // The system's button, invisible over the whole row: apps can't open the picker themselves.
        const Positioned.fill(child: UiKitView(viewType: 'com.pinepods/route_picker')),
      ],
    );
  }
}

class _DeviceRow extends StatelessWidget {
  const _DeviceRow({super.key, required this.service, required this.device});

  final NowPlayingService service;
  final NowPlayingDevice device;

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final label = deviceLabel(device);
    final canSend = service.hasLocalPlayback && device.supports('play_episode');
    final hasEpisode = device.episodeId != 0;
    void send(String action, [Map<String, dynamic> args = const {}]) => service.sendCommand(device.deviceId, action, args);

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(deviceIcon(device.deviceType), size: 18),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  label,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(fontWeight: FontWeight.bold),
                ),
              ),
              Text(_stateText(context, device), style: theme.textTheme.bodySmall),
            ],
          ),
          // Idle devices (connected, nothing loaded) are listed so they can be
          // targeted, but there's nothing to transport-control or take over.
          if (hasEpisode) ...[
            const SizedBox(height: 4),
            Text(device.title, maxLines: 1, overflow: TextOverflow.ellipsis),
            _RemoteSeek(service: service, device: device),
            Row(
              children: [
                if (device.supports('skip_back'))
                  IconButton(
                    tooltip: l.skip_back_15s,
                    icon: const Icon(PhosphorIconsRegular.arrowCounterClockwise),
                    onPressed: () => send('skip_back', const {'seconds': 15}),
                  ),
                if (device.supports(device.playing ? 'pause' : 'play'))
                  IconButton(
                    tooltip: device.playing ? l.pause_button_label : l.play,
                    icon: Icon(device.playing ? PhosphorIconsFill.pause : PhosphorIconsFill.play),
                    onPressed: () => send(device.playing ? 'pause' : 'play'),
                  ),
                if (device.supports('skip_forward'))
                  IconButton(
                    tooltip: l.skip_forward_30s,
                    icon: const Icon(PhosphorIconsRegular.arrowClockwise),
                    onPressed: () => send('skip_forward', const {'seconds': 30}),
                  ),
                if (device.supports('next'))
                  IconButton(
                    tooltip: l.device_next,
                    icon: const Icon(PhosphorIconsRegular.skipForward),
                    onPressed: () => send('next'),
                  ),
                const Spacer(),
                if (device.isSpeaker && device.supports('set_speed')) _speedMenu(context, send),
                if (device.supports('sleep_timer')) _sleepMenu(context, send),
              ],
            ),
          ],
          if (device.volumeLevel != null && device.supports('volume_set'))
            _RemoteVolume(service: service, device: device),
          if (device.controls.isNotEmpty) DeviceControls(service: service, device: device),
          if (hasEpisode || canSend)
            Align(
              alignment: AlignmentDirectional.centerEnd,
              child: Wrap(
                children: [
                  if (hasEpisode && device.supports('stop'))
                    TextButton.icon(
                      style: accentTextButton(context),
                      icon: const Icon(PhosphorIconsRegular.stop, size: 18),
                      label: Text(l.device_stop),
                      onPressed: () => send('stop'),
                    ),
                  if (canSend) _sendHereButton(context, label),
                  if (hasEpisode)
                    TextButton.icon(
                      style: accentTextButton(context),
                      icon: const Icon(PhosphorIconsRegular.playCircle, size: 18),
                      label: Text(l.play_here),
                      onPressed: () {
                        service.playHere(device);
                        Navigator.of(context).pop();
                      },
                    ),
                ],
              ),
            ),
        ],
      ),
    );
  }

  Widget _speedMenu(BuildContext context, void Function(String, [Map<String, dynamic>]) send) {
    final speed = device.speed > 0 ? device.speed : 1.0;
    String text(double v) => '${v.toStringAsFixed(2).replaceFirst(RegExp(r'0$'), '')}x';
    return PopupMenuButton<double>(
      tooltip: L.of(context)!.playback_speed_label,
      initialValue: speed,
      onSelected: (v) => send('set_speed', {'speed': v}),
      itemBuilder: (_) => [
        for (final v in const [0.75, 1.0, 1.25, 1.5, 1.75, 2.0]) PopupMenuItem(value: v, child: Text(text(v))),
      ],
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Text(text(speed), style: const TextStyle(fontWeight: FontWeight.w600)),
      ),
    );
  }

  Widget _sleepMenu(BuildContext context, void Function(String, [Map<String, dynamic>]) send) {
    final l = L.of(context)!;
    final timer = device.sleepTimer;
    final minutes = timer?.endsAt?.difference(DateTime.now()).inMinutes;
    final left = switch (timer) {
      null => null,
      RemoteSleepTimer(endsAt: != null) => l.sleep_minute_label('${(minutes ?? 0) < 0 ? 0 : minutes! + 1}'),
      RemoteSleepTimer(episodes: 1) => l.sleep_episode_label,
      _ => '${timer.episodes}',
    };
    return PopupMenuButton<Map<String, dynamic>>(
      tooltip: left ?? l.sleep_timer_label,
      onSelected: (args) => send('sleep_timer', args),
      itemBuilder: (_) => [
        if (left != null) PopupMenuItem(enabled: false, child: Text(left)),
        PopupMenuItem(value: const {'mode': 'off'}, child: Text(l.sleep_off_label)),
        PopupMenuItem(value: const {'mode': 'end_of_episode'}, child: Text(l.sleep_episode_label)),
        for (final m in const [15, 30, 45, 60])
          PopupMenuItem(value: {'mode': 'minutes', 'minutes': m}, child: Text(l.sleep_minute_label('$m'))),
      ],
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Icon(
          timer == null ? PhosphorIconsRegular.moon : PhosphorIconsFill.moon,
          color: timer == null ? null : Theme.of(context).colorScheme.primary,
        ),
      ),
    );
  }

  /// Push this device's playback to [device] at the live position; the local
  /// player pauses once the server confirms delivery.
  Widget _sendHereButton(BuildContext context, String label) {
    return TextButton.icon(
      style: accentTextButton(context),
      icon: const Icon(PhosphorIconsRegular.screencast, size: 18),
      label: Text(L.of(context)!.send_to_device(label)),
      onPressed: () {
        final outcome = service.sendPlaybackTo(device.deviceId);
        if (outcome != null) {
          final messenger = ScaffoldMessenger.maybeOf(context);
          Navigator.of(context).pop();
          _announce(messenger, L.current.sent_to_device(label), outcome);
        }
      },
    );
  }
}

/// A slider for something that lives on another device: follows the finger at
/// once, sends when it's let go, and then goes back to what the device says.
class _RemoteSlider extends StatefulWidget {
  const _RemoteSlider({
    required this.value,
    required this.max,
    required this.label,
    required this.onChanged,
    this.format,
    this.enabled = true,
  });

  final double value;
  final double max;
  final String label;
  final String Function(double)? format;
  final bool enabled;
  final ValueChanged<double> onChanged;

  @override
  State<_RemoteSlider> createState() => _RemoteSliderState();
}

class _RemoteSliderState extends State<_RemoteSlider> {
  double? _picked;
  Timer? _forget;

  @override
  void dispose() {
    _forget?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final value = (_picked ?? widget.value).clamp(0.0, widget.max).toDouble();
    String text(double v) => widget.format?.call(v) ?? '${v.round()}%';
    return Semantics(
      label: widget.label,
      child: SliderTheme(
        data: SliderTheme.of(context).copyWith(
          trackHeight: 3,
          thumbShape: const RoundSliderThumbShape(enabledThumbRadius: 6),
          overlayShape: const RoundSliderOverlayShape(overlayRadius: 14),
        ),
        child: Row(
          children: [
            if (widget.format != null) Text(text(value), style: Theme.of(context).textTheme.bodySmall),
            Expanded(
              child: Slider(
                value: value,
                max: widget.max,
                semanticFormatterCallback: text,
                onChanged: widget.enabled
                    ? (v) {
                        _forget?.cancel();
                        setState(() => _picked = v);
                      }
                    : null,
                onChangeEnd: (v) {
                  widget.onChanged(v);
                  _forget = Timer(const Duration(milliseconds: 2500), () => setState(() => _picked = null));
                },
              ),
            ),
            if (widget.format != null) Text(text(widget.max), style: Theme.of(context).textTheme.bodySmall),
          ],
        ),
      ),
    );
  }
}

/// Rebuilds every second while [device] plays, so its position moves.
class RemotePositionBuilder extends StatelessWidget {
  const RemotePositionBuilder({super.key, required this.device, required this.builder});

  final NowPlayingDevice device;
  final Widget Function(BuildContext context, double position) builder;

  @override
  Widget build(BuildContext context) {
    if (!device.playing) return builder(context, device.positionNow);
    return StreamBuilder<void>(
      stream: Stream<void>.periodic(const Duration(seconds: 1)),
      builder: (context, _) => builder(context, device.positionNow),
    );
  }
}

class _RemoteSeek extends StatelessWidget {
  const _RemoteSeek({required this.service, required this.device});

  final NowPlayingService service;
  final NowPlayingDevice device;

  @override
  Widget build(BuildContext context) {
    return RemotePositionBuilder(
      device: device,
      builder: (context, position) => device.durationSec > 0
          ? _RemoteSlider(
              value: position,
              max: device.durationSec,
              label: L.of(context)!.device_position,
              format: _fmtTime,
              enabled: device.supports('seek'),
              onChanged: (v) => service.sendCommand(device.deviceId, 'seek', {'position_sec': v.roundToDouble()}),
            )
          : Text(_fmtTime(position), style: Theme.of(context).textTheme.bodySmall),
    );
  }
}

class _RemoteVolume extends StatelessWidget {
  const _RemoteVolume({required this.service, required this.device});

  final NowPlayingService service;
  final NowPlayingDevice device;

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final level = device.volumeLevel ?? 0;
    return Row(
      children: [
        IconButton(
          tooltip: device.volumeMuted ? l.device_unmute : l.device_mute,
          icon: Icon(device.volumeMuted
              ? PhosphorIconsRegular.speakerX
              : level < 50
                  ? PhosphorIconsRegular.speakerLow
                  : PhosphorIconsRegular.speakerHigh),
          onPressed: device.supports('volume_mute')
              ? () => service.sendCommand(device.deviceId, 'volume_mute', {'muted': !device.volumeMuted})
              : null,
        ),
        Expanded(
          child: _RemoteSlider(
            value: level,
            max: 100,
            label: l.device_volume,
            onChanged: (v) => service.sendCommand(device.deviceId, 'volume_set', {'volume_level': v.roundToDouble()}),
          ),
        ),
      ],
    );
  }
}
