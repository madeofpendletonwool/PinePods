// Now-playing sessions + cross-device remote control (mobile client).
//
// Holds a single persistent, authenticated WebSocket per install that reports
// this device's playback to the server (a best-effort mirror) and receives the
// user's device list plus advisory remote-control commands. The local player
// stays authoritative — inbound commands are applied to it, never the other way
// around, and a dead socket only ever costs remote control (HTTP position
// reporting remains the fallback). Mirrors web/src/requests/now_playing.rs.

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:device_info_plus/device_info_plus.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:logging/logging.dart';
import 'package:web_socket_channel/web_socket_channel.dart';
import 'package:web_socket_channel/status.dart' as ws_status;

import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/l10n/L.dart';

/// Mirror of the server's `NowPlayingSnapshot` (see rust-api models.rs).
class NowPlayingDevice {
  final String deviceId;
  final String deviceName;
  final String deviceType;
  final int episodeId;
  final bool isYoutube;
  final String title;
  final String artworkUrl;
  final double positionSec;
  final double durationSec;
  final bool playing;
  final double speed;
  final int updatedAt;

  /// Actions the device says it applies. Empty: it predates the `capabilities`
  /// connect parameter, so it handles [legacyActions].
  final List<String> capabilities;

  /// Another user, or another app, is using this speaker or TV.
  final bool inUse;

  /// 0-100, from devices that have a volume of their own.
  final double? volumeLevel;
  final bool volumeMuted;
  final RemoteSleepTimer? sleepTimer;

  /// What else it has to control, from a plugin's device.
  final List<DeviceControl> controls;

  /// When this position was heard.
  final DateTime? receivedAt;

  /// What every client applied before devices could list their actions.
  static const legacyActions = [
    'play',
    'pause',
    'seek',
    'skip_forward',
    'skip_back',
    'set_speed',
    'play_episode',
  ];

  const NowPlayingDevice({
    required this.deviceId,
    required this.deviceName,
    required this.deviceType,
    required this.episodeId,
    required this.isYoutube,
    required this.title,
    required this.artworkUrl,
    required this.positionSec,
    required this.durationSec,
    required this.playing,
    required this.speed,
    required this.updatedAt,
    this.capabilities = const [],
    this.inUse = false,
    this.volumeLevel,
    this.volumeMuted = false,
    this.sleepTimer,
    this.controls = const [],
    this.receivedAt,
  });

  /// A speaker or TV the server plays on: it has no app of its own to control
  /// it with.
  bool get isSpeaker => deviceType == 'Speaker' || deviceType == 'TV';

  /// Where it is now, going by the clock since it last said so.
  double get positionNow {
    final heard = receivedAt;
    var position = positionSec;
    if (playing && heard != null) {
      position += DateTime.now().difference(heard).inMilliseconds / 1000 * (speed > 0 ? speed : 1);
    }
    return durationSec > 0 && position > durationSec ? durationSec : position;
  }

  /// Whether this device applies [action], so the UI can hide controls it lacks.
  bool supports(String action) => capabilities.isEmpty
      ? legacyActions.contains(action)
      : capabilities.contains(action);

  static double _toDouble(dynamic v) => (v is num) ? v.toDouble() : 0.0;
  static int _toInt(dynamic v) => (v is num) ? v.toInt() : 0;

  factory NowPlayingDevice.fromJson(Map<String, dynamic> json, {DateTime? receivedAt}) {
    return NowPlayingDevice(
      deviceId: json['device_id'] as String? ?? '',
      deviceName: json['device_name'] as String? ?? '',
      deviceType: json['device_type'] as String? ?? '',
      episodeId: _toInt(json['episode_id']),
      isYoutube: json['is_youtube'] as bool? ?? false,
      title: json['title'] as String? ?? '',
      artworkUrl: json['artwork_url'] as String? ?? '',
      positionSec: _toDouble(json['position_sec']),
      durationSec: _toDouble(json['duration_sec']),
      playing: json['playing'] as bool? ?? false,
      speed: _toDouble(json['speed']),
      updatedAt: _toInt(json['updated_at']),
      capabilities:
          (json['capabilities'] as List?)?.whereType<String>().toList() ??
              const [],
      inUse: json['in_use'] == true,
      volumeLevel: (json['volume_level'] as num?)?.toDouble(),
      volumeMuted: json['volume_muted'] == true,
      sleepTimer: RemoteSleepTimer.fromJson(json['sleep_timer']),
      controls: DeviceControl.listFromJson(json['controls']),
      receivedAt: receivedAt,
    );
  }
}

/// When a device stops by itself: at a time, or after some episodes.
class RemoteSleepTimer {
  final DateTime? endsAt;
  final int? episodes;

  const RemoteSleepTimer({this.endsAt, this.episodes});

  static RemoteSleepTimer? fromJson(dynamic json) {
    if (json is! Map) return null;
    return switch (json['mode']) {
      'minutes' => RemoteSleepTimer(
          endsAt: DateTime.fromMillisecondsSinceEpoch(NowPlayingDevice._toInt(json['ends_at']) * 1000)),
      'end_of_episode' => const RemoteSleepTimer(episodes: 1),
      'episodes' => RemoteSleepTimer(episodes: NowPlayingDevice._toInt(json['left'])),
      _ => null,
    };
  }
}

/// What to tell the user when [name] didn't do what was asked. [reason] is the
/// server's code; other apps' devices and older servers give none.
String commandErrorText(String name, String? reason) => switch (reason) {
      null => L.current.device_offline_not_delivered(name),
      'offline' => L.current.device_not_reachable(name),
      'in_use' => L.current.device_error_in_use(name),
      'unplayable' || 'not_found' => L.current.device_error_unplayable(name),
      'cannot_reach_server' => L.current.device_error_cannot_reach_server(name),
      'no_server_address' => L.current.device_error_no_server_address(name),
      'not_downloaded' => L.current.device_error_not_downloaded(name),
      'nothing_next' => L.current.device_error_nothing_next,
      'invalid' => L.current.device_error_invalid(name),
      'unsupported' => L.current.device_error_unsupported(name),
      _ => L.current.device_error_failed(name),
    };

/// An episode sent to another device.
class _Asked {
  _Asked(this.cmdId, this.target, this.episodeId, this.isYoutube, {required this.handoff});

  final String cmdId;
  final String target;
  final int episodeId;
  final bool isYoutube;

  /// It plays here; that stops only once the other device has it, so one that's
  /// offline doesn't strand playback.
  final bool handoff;
  final DateTime at = DateTime.now();

  /// The answer was lost or came too early: the device list tells instead.
  bool unsure = false;

  /// How long after sending an episode a device that starts it did so because
  /// of that.
  static const within = Duration(minutes: 2);
}

/// Manages the now-playing socket, exposes the user's other devices to the UI
/// (via [devices] / [connected]), and applies inbound remote commands to the
/// local player. Best-effort throughout: playback never blocks on this service.
class NowPlayingService {
  NowPlayingService({
    required AudioPlayerService audioPlayerService,
    required PinepodsService pinepodsService,
    required PinepodsAudioService pinepodsAudioService,
    this.idleAfter = const Duration(minutes: 10),
  })  : _audioPlayerService = audioPlayerService,
        _pinepodsService = pinepodsService,
        _pinepodsAudioService = pinepodsAudioService {
    ServerConnection.instance.addListener(_onServerAddressChanged);
  }

  final log = Logger('NowPlayingService');

  final AudioPlayerService _audioPlayerService;
  final PinepodsService _pinepodsService;
  final PinepodsAudioService _pinepodsAudioService;

  static const _storage = FlutterSecureStorage();
  static const _deviceIdKey = 'pinepods_device_id';

  /// The user's other active devices (this device is excluded by the server).
  final ValueNotifier<List<NowPlayingDevice>> devices =
      ValueNotifier<List<NowPlayingDevice>>(const []);

  /// Whether the socket is currently open.
  final ValueNotifier<bool> connected = ValueNotifier<bool>(false);

  /// Last command the server couldn't deliver (target offline), for the UI to
  /// surface; null when there's nothing to report.
  final ValueNotifier<String?> lastCommandError = ValueNotifier<String?>(null);

  /// Close code the server sends when a newer connection took over our
  /// device_id (rust-api handlers/nowplaying.rs `CLOSE_REPLACED`).
  static const _closeReplaced = 4000;

  // What this device last reported, so "Send to" can hand it off.
  int? _reportedEpisodeId;
  bool _reportedIsYoutube = false;
  double _reportedPositionSec = 0;

  /// The last episode sent to another device, until it's known how that went.
  _Asked? _asked;

  /// Commands whose outcome someone waits for.
  final Map<String, Completer<String?>> _waiting = {};

  int _cmdSeq = 0;

  WebSocketChannel? _channel;

  /// The server address the socket was opened to.
  String? _connectedAddress;
  StreamSubscription? _channelSub;
  Timer? _reconnectTimer;

  /// Consecutive failed connects; drives the reconnect backoff so a server
  /// without this endpoint (or an unreachable one) isn't dialled every 10s
  /// forever.
  int _failedAttempts = 0;

  String? _deviceId;
  String? _deviceName;
  String _deviceType = 'Mobile'; // i18n-ignore

  /// The actions [_applyCommand] handles, announced on connect.
  static const _capabilities =
      'play,pause,seek,skip_forward,skip_back,set_speed,play_episode';

  // Credentials of the currently-connected session; reused for `play_episode`.
  String? _server;
  String? _apiKey;
  int? _userId;

  /// What this device last reported, sent again when the socket reopens.
  Map<String, dynamic>? _lastReport;

  /// With the app in the background and nothing playing there is no one to
  /// serve, but every ping from the server still wakes the phone. After
  /// [idleAfter] of that the socket is closed until the app is opened or plays.
  final Duration idleAfter;
  bool _visible = true;
  bool _playing = false;
  bool _idle = false;
  Timer? _idleTimer;

  /// Set true by [disconnect] so an intentional close doesn't trigger a reconnect.
  bool _closing = false;

  /// Bumped on every [connect]/[_teardown] so an in-flight connect whose async
  /// setup was superseded by a newer call bails out instead of leaking a socket.
  int _connectGen = 0;

  Future<String>? _deviceIdLookup;

  String? get selfDeviceId => _deviceId;

  /// Stable per-install device id, persisted in secure storage.
  /// Shared by overlapping connects, which would otherwise each make up an id.
  Future<String> _getOrCreateDeviceId() async {
    final known = _deviceId;
    return known ?? await (_deviceIdLookup ??= _loadDeviceId());
  }

  Future<String> _loadDeviceId() async {
    try {
      final existing = await _storage.read(key: _deviceIdKey);
      if (existing != null && existing.isNotEmpty) {
        _deviceId = existing;
        return existing;
      }
    } catch (e) {
      log.fine('Could not read device id from secure storage: $e');
    }
    final generated = _generateId();
    try {
      await _storage.write(key: _deviceIdKey, value: generated);
    } catch (e) {
      log.fine('Could not persist device id (continuing): $e');
    }
    _deviceId = generated;
    return generated;
  }

  /// Take a fresh device id. Used when the server says another live connection
  /// holds ours (e.g. secure storage restored onto a second phone), so the two
  /// installs stop evicting each other.
  Future<void> _rotateDeviceId() async {
    final generated = _generateId();
    try {
      await _storage.write(key: _deviceIdKey, value: generated);
    } catch (e) {
      log.fine('Could not persist rotated device id (continuing): $e');
    }
    _deviceId = generated;
  }

  String _generateId() {
    final rand = Random.secure();
    final bytes = List<int>.generate(16, (_) => rand.nextInt(256));
    return bytes.map((b) => b.toRadixString(16).padLeft(2, '0')).join();
  }

  Future<void> _resolveDeviceInfo() async {
    _deviceType = Platform.isIOS ? 'iOS' : 'Android'; // i18n-ignore
    if (_deviceName != null) return;
    try {
      final info = DeviceInfoPlugin();
      if (Platform.isIOS) {
        final ios = await info.iosInfo;
        _deviceName = ios.name.isNotEmpty ? ios.name : ios.utsname.machine;
      } else {
        final android = await info.androidInfo;
        _deviceName = android.model.isNotEmpty ? android.model : 'Android'; // i18n-ignore
      }
    } catch (e) {
      log.fine('Could not read device info (continuing): $e');
      _deviceName = _deviceType;
    }
  }

  /// Open (or re-target) the now-playing socket for the given session. Idempotent:
  /// a no-op when already connected to the same server/user. Reconnection is
  /// best-effort — a dropped socket costs remote control, never local playback.
  Future<void> connect({
    required String server,
    required String apiKey,
    required int userId,
  }) async {
    final normalizedServer = server.trim().replaceAll(RegExp(r'/$'), '');

    // Already connected to this exact session — nothing to do.
    if (_channel != null &&
        _server == normalizedServer &&
        _apiKey == apiKey &&
        _userId == userId) {
      return;
    }

    // Switching sessions (or first connect): tear down any existing socket.
    _teardown();
    _closing = false;
    _idle = false;
    _updateIdle();
    final gen = ++_connectGen;

    _server = normalizedServer;
    _apiKey = apiKey;
    _userId = userId;

    final deviceId = await _getOrCreateDeviceId();
    await _resolveDeviceInfo();

    // A newer connect/teardown superseded us while awaiting the setup above.
    if (_closing || gen != _connectGen) return;

    final clean = normalizedServer
        .replaceFirst('https://', '')
        .replaceFirst('http://', '');
    final proto = normalizedServer.startsWith('https://') ? 'wss' : 'ws';
    final uri = Uri.parse(
      '$proto://$clean/ws/api/nowplaying/$userId'
      '?api_key=${Uri.encodeComponent(apiKey)}'
      '&device_id=${Uri.encodeComponent(deviceId)}'
      '&device_name=${Uri.encodeComponent(_deviceName ?? _deviceType)}'
      '&device_type=${Uri.encodeComponent(_deviceType)}'
      '&capabilities=${Uri.encodeComponent(_capabilities)}',
    );

    try {
      _connectedAddress = ServerConnection.instance.activeAddress;
      final channel = WebSocketChannel.connect(uri);
      _channel = channel;
      _channelSub = channel.stream.listen(
        _handleInbound,
        onError: (e) {
          log.fine('Now-playing socket error: $e');
          _onDisconnected();
        },
        onDone: () => _onDisconnected(closeCode: channel.closeCode),
        cancelOnError: true,
      );
      log.info('Now-playing socket connecting to $proto://$clean (device $deviceId)');
      // A failed handshake also surfaces on the stream (handled above); this
      // just keeps `ready`'s error from escaping as an unhandled exception.
      channel.ready.then((_) {
        if (_channel != channel) return;
        _failedAttempts = 0;
        connected.value = true;
        final report = _lastReport;
        if (report != null) _send(report);
      }, onError: (Object e) {});
    } catch (e) {
      log.fine('Now-playing socket failed to open (continuing): $e');
      _onDisconnected();
    }
  }

  void _onDisconnected({int? closeCode}) {
    connected.value = false;
    devices.value = const [];
    _asked?.unsure = true;
    _channelSub?.cancel();
    _channelSub = null;
    _channel = null;
    if (_closing) return;
    _reconnectTimer?.cancel();
    final server = _server;
    final apiKey = _apiKey;
    final userId = _userId;
    if (server == null || apiKey == null || userId == null) return;
    // Another live connection took over our id: rotate it and reconnect promptly,
    // rather than reclaiming the old id and evicting the other one in a loop.
    final replaced = closeCode == _closeReplaced;
    if (replaced) log.info('Now-playing device id taken over elsewhere; rotating');
    final delay = replaced ? const Duration(seconds: 1) : _nextBackoff();
    _reconnectTimer = Timer(delay, () async {
      if (_closing) return;
      if (replaced) await _rotateDeviceId();
      connect(server: server, apiKey: apiKey, userId: userId);
    });
  }

  /// 10s, 20s, 40s ... capped at 5 minutes.
  Duration _nextBackoff() {
    final seconds = 10 * (1 << _failedAttempts.clamp(0, 5));
    _failedAttempts++;
    return Duration(seconds: seconds.clamp(10, 300));
  }

  void _teardown() {
    _connectGen++;
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
    _channelSub?.cancel();
    _channelSub = null;
    final channel = _channel;
    _channel = null;
    _asked?.unsure = true;
    if (channel != null) {
      try {
        channel.sink.close(ws_status.normalClosure);
      } catch (_) {}
    }
    connected.value = false;
    devices.value = const [];
  }

  /// The server is reached at another address now: dial that one straight away.
  void _onServerAddressChanged() {
    final server = _server;
    final apiKey = _apiKey;
    final userId = _userId;
    final address = ServerConnection.instance.activeAddress;
    if (_closing || _idle || server == null || apiKey == null || userId == null || address == null) return;
    if (_channel != null && address == _connectedAddress) return;
    _failedAttempts = 0;
    _teardown();
    connect(server: server, apiKey: apiKey, userId: userId);
  }

  /// Intentionally close the socket (e.g. on logout). Cancels reconnection.
  void disconnect() {
    _closing = true;
    _failedAttempts = 0;
    _teardown();
    _idleTimer?.cancel();
    _idleTimer = null;
    _lastReport = null;
    _server = null;
    _apiKey = null;
    _userId = null;
  }

  /// The app came on screen or left it.
  void setVisible(bool visible) {
    _visible = visible;
    _updateIdle();
  }

  void _updateIdle() {
    if (!_visible && !_playing) {
      if (!_idle) _idleTimer ??= Timer(idleAfter, _goIdle);
      return;
    }
    _idleTimer?.cancel();
    _idleTimer = null;
    final server = _server;
    final apiKey = _apiKey;
    final userId = _userId;
    if (!_idle || server == null || apiKey == null || userId == null) return;
    _failedAttempts = 0;
    connect(server: server, apiKey: apiKey, userId: userId);
  }

  void _goIdle() {
    _idleTimer = null;
    if (_server == null) return;
    log.info('In the background with nothing playing - closing the now-playing socket');
    _idle = true;
    _teardown();
  }

  void _send(Map<String, dynamic> msg) {
    final channel = _channel;
    if (channel == null) return;
    try {
      channel.sink.add(jsonEncode(msg));
    } catch (e) {
      log.fine('Now-playing send failed (continuing): $e');
    }
  }

  /// Report this device's current playback state (best-effort). Called from the
  /// audio service's periodic tick; also refreshes the snapshot TTL while paused.
  void reportNowPlaying({
    required int episodeId,
    required bool isYoutube,
    required String title,
    required String artworkUrl,
    required double positionSec,
    required double durationSec,
    required bool playing,
    required double speed,
  }) {
    _reportedEpisodeId = episodeId;
    _reportedIsYoutube = isYoutube;
    _reportedPositionSec = positionSec;
    _playing = playing;
    final report = _lastReport = {
      'type': 'report',
      'episode_id': episodeId,
      'is_youtube': isYoutube,
      'title': title,
      'artwork_url': artworkUrl,
      'position_sec': positionSec,
      'duration_sec': durationSec,
      'playing': playing,
      'speed': speed,
    };
    _updateIdle();
    _send(report);
  }

  void sendHeartbeat() => _send({'type': 'heartbeat'});

  /// Send an advisory remote-control command to another device. If the server
  /// reports the target offline, [lastCommandError] is set.
  /// Returns the correlation id the server echoes back in its `ack`.
  String sendCommand(String targetDeviceId, String action,
      [Map<String, dynamic> args = const {}]) {
    lastCommandError.value = null;
    final cmdId = '${++_cmdSeq}';
    _send({
      'type': 'command',
      'target_device_id': targetDeviceId,
      'action': action,
      'args': args,
      'cmd_id': cmdId,
    });
    return cmdId;
  }

  /// "Play on ▸": start an episode on another device. With no position the
  /// target resumes from the server-stored listen position.
  /// Completes with what went wrong, or null.
  Future<String?> playOnDevice(String targetDeviceId, int episodeId, bool isYoutube) {
    final cmdId = sendCommand(targetDeviceId, 'play_episode', {
      'episode_id': episodeId,
      'is_youtube': isYoutube,
    });
    _asked = _Asked(cmdId, targetDeviceId, episodeId, isYoutube, handoff: false);
    return _outcome(cmdId);
  }

  /// Set one of a device's own controls; a button has no [value].
  /// Completes with what went wrong, or null.
  Future<String?> setControl(NowPlayingDevice device, String id, [Object? value]) async {
    if (_channel == null) return lastCommandError.value = commandErrorText(device.deviceName.isEmpty ? L.current.that_device : device.deviceName, null);
    return _outcome(sendCommand(device.deviceId, 'control', {'id': id, 'value': ?value}));
  }

  /// Go on from [seconds] on the speaker or TV that has this episode. False
  /// when none does.
  bool speakerPlaysFrom(int episodeId, bool isYoutube, double seconds) {
    final having = devices.value
        .where((d) => d.isSpeaker && d.episodeId != 0 && d.episodeId == episodeId && d.isYoutube == isYoutube)
        .toList();
    if (having.isEmpty) return false;
    final device = having.firstWhere((d) => d.playing, orElse: () => having.first);
    sendCommand(device.deviceId, 'seek', {'position_sec': seconds < 0 ? 0 : seconds});
    if (!device.playing) sendCommand(device.deviceId, 'play');
    return true;
  }

  Future<String?> _outcome(String cmdId) {
    final completer = _waiting[cmdId] = Completer<String?>();
    // A speaker may take a while to start; one that says nothing isn't an error.
    return completer.future.timeout(const Duration(seconds: 60), onTimeout: () {
      _waiting.remove(cmdId);
      return null;
    });
  }

  /// Whether something is loaded here that [sendPlaybackTo] could hand off.
  bool get hasLocalPlayback =>
      _reportedEpisodeId != null && _audioPlayerService.nowPlaying != null;

  /// "Send to ▸": hand off what this device is playing to another device at the
  /// live position — the push mirror of [playHere]. The local player pauses once
  /// the server acks delivery. Returns null when nothing is playing here, else
  /// what went wrong, or null.
  Future<String?>? sendPlaybackTo(String targetDeviceId) {
    final episodeId = _reportedEpisodeId;
    if (episodeId == null || _audioPlayerService.nowPlaying == null) return null;
    final live = _audioPlayerService.playPosition?.valueOrNull;
    final positionSec =
        live?.position.inSeconds.toDouble() ?? _reportedPositionSec;
    final cmdId = sendCommand(targetDeviceId, 'play_episode', {
      'episode_id': episodeId,
      'is_youtube': _reportedIsYoutube,
      'position_sec': positionSec,
      // So a speaker goes on with the same playlist.
      'playlist_id': ?_pinepodsAudioService.currentPlaylistId,
    });
    _asked = _Asked(cmdId, targetDeviceId, episodeId, _reportedIsYoutube, handoff: true);
    return _outcome(cmdId);
  }

  void _handleInbound(dynamic raw) {
    if (raw is! String) return;
    Map<String, dynamic> msg;
    try {
      final decoded = jsonDecode(raw);
      if (decoded is! Map) return;
      msg = decoded.cast<String, dynamic>();
    } catch (_) {
      return;
    }

    switch (msg['type'] as String?) {
      case 'devices':
        final list = (msg['devices'] as List?) ?? const [];
        final now = DateTime.now();
        final known = {for (final d in devices.value) d.deviceId: d};
        devices.value = list
            .whereType<Map>()
            .map((d) {
              // The list comes again whenever any device reports; only a new
              // report says where this one is now.
              final old = known[d['device_id']];
              final same = old != null &&
                  old.updatedAt == NowPlayingDevice._toInt(d['updated_at']) &&
                  old.positionSec == NowPlayingDevice._toDouble(d['position_sec']);
              return NowPlayingDevice.fromJson(d.cast<String, dynamic>(), receivedAt: same ? old.receivedAt : now);
            })
            .where((d) => d.deviceId != _deviceId)
            .toList();
        _startedAfterAll();
        break;
      case 'command':
        final action = msg['action'] as String?;
        if (action == null) break;
        final args = (msg['args'] is Map)
            ? (msg['args'] as Map).cast<String, dynamic>()
            : <String, dynamic>{};
        // Advisory: apply to our local, authoritative player.
        unawaited(_applyCommand(action, args));
        break;
      case 'ack':
        final cmdId = msg['cmd_id'] as String?;
        final asked = _asked?.cmdId == cmdId ? _asked : null;
        if (msg['reason'] == 'offline') {
          // Or a speaker that takes long to start.
          asked?.unsure = true;
        } else if (asked != null) {
          _asked = null;
        }
        if (msg['ok'] == true && asked != null && asked.handoff) {
          final speaker = devices.value.any((d) => d.deviceId == msg['target_device_id'] && d.isSpeaker);
          // The mini player is the speaker's now; the episode isn't in two places.
          unawaited(speaker ? _audioPlayerService.stop() : _applyCommand('pause', const {}));
        }
        String? error;
        if (msg['ok'] == false) {
          final targetId = msg['target_device_id'] as String?;
          final match = devices.value.where((d) => d.deviceId == targetId);
          final name = match.isNotEmpty && match.first.deviceName.isNotEmpty
              ? match.first.deviceName
              : L.current.that_device;
          error = commandErrorText(name, msg['reason'] as String?);
          lastCommandError.value = error;
        }
        _waiting.remove(cmdId)?.complete(error);
        break;
    }
  }

  /// Settles what was sent to a speaker when its answer said otherwise or never
  /// came, but the speaker has the episode.
  void _startedAfterAll() {
    final asked = _asked;
    if (asked == null || !asked.unsure || DateTime.now().difference(asked.at) > _Asked.within) return;
    final started = devices.value.any((d) =>
        d.deviceId == asked.target && d.isSpeaker && d.playing && d.episodeId == asked.episodeId && d.isYoutube == asked.isYoutube);
    if (!started) return;
    _asked = null;
    lastCommandError.value = null;
    _waiting.remove(asked.cmdId)?.complete(null);
    if (asked.handoff &&
        _audioPlayerService.nowPlaying != null &&
        _reportedEpisodeId == asked.episodeId &&
        _reportedIsYoutube == asked.isYoutube) {
      unawaited(_audioPlayerService.stop());
    }
  }

  /// Apply an inbound remote command to the local player. Transport commands act
  /// on the current episode; `play_episode` fetches the target and starts it here.
  Future<void> _applyCommand(String action, Map<String, dynamic> args) async {
    try {
      switch (action) {
        case 'play':
          await _audioPlayerService.play();
          break;
        case 'pause':
          await _audioPlayerService.pause();
          break;
        case 'seek':
          final sec = (args['position_sec'] as num?)?.toDouble();
          if (sec != null) {
            await _audioPlayerService.seek(position: sec.clamp(0, double.infinity).round());
          }
          break;
        case 'skip_forward':
          final by = (args['seconds'] as num?)?.toDouble() ?? 30.0;
          await _seekRelative(by);
          break;
        case 'skip_back':
          final by = (args['seconds'] as num?)?.toDouble() ?? 15.0;
          await _seekRelative(-by);
          break;
        case 'set_speed':
          final speed = (args['speed'] as num?)?.toDouble();
          if (speed != null) await _audioPlayerService.setPlaybackSpeed(speed);
          break;
        case 'play_episode':
          final id = (args['episode_id'] as num?)?.toInt();
          if (id != null) {
            // A handoff carries the sender's live position; otherwise resume
            // from the server-stored one.
            await _playEpisodeById(
              id,
              args['is_youtube'] == true,
              positionSec: (args['position_sec'] as num?)?.toDouble(),
            );
          }
          break;
        default:
          log.fine('Ignoring unknown remote command: $action');
      }
    } catch (e) {
      log.warning('Failed to apply remote command "$action" (playback continues): $e');
    }
  }

  Future<void> _seekRelative(double deltaSec) async {
    // valueOrNull: playPosition is an unseeded BehaviorSubject; .value throws
    // until the first position event (e.g. a skip command right after connect).
    final pos = _audioPlayerService.playPosition?.valueOrNull;
    if (pos == null) return;
    final target = (pos.position.inSeconds + deltaSec).clamp(0, double.infinity);
    await _audioPlayerService.seek(position: target.round());
  }

  /// Take over another device's episode on *this* device ("Play here" in the
  /// UI): pause the source if it's playing (advisory) so it doesn't keep going in
  /// two places, and resume at its live position rather than the staler
  /// server-stored one. Mirrors web remote_devices.rs.
  Future<void> playHere(NowPlayingDevice source) async {
    final positionSec = source.positionNow;
    if (source.supports('stop')) {
      // Free the speaker for others.
      sendCommand(source.deviceId, 'stop');
    } else if (source.playing && source.supports('pause')) {
      sendCommand(source.deviceId, 'pause');
    }
    await _playEpisodeById(
      source.episodeId,
      source.isYoutube,
      positionSec: positionSec,
    );
  }

  Future<void> _playEpisodeById(int episodeId, bool isYoutube,
      {double? positionSec}) async {
    final server = _server;
    final apiKey = _apiKey;
    final userId = _userId;
    if (server == null || apiKey == null || userId == null) return;

    _pinepodsService.setCredentials(server, apiKey);
    final episode = await _pinepodsService.getEpisodeMetadata(
      episodeId,
      userId,
      isYoutube: isYoutube,
    );
    if (episode == null) {
      log.fine('Remote play_episode: metadata not found for $episodeId');
      return;
    }
    final resumeAt = (positionSec != null && positionSec.isFinite && positionSec > 0)
        ? episode.withListenDuration(positionSec.round())
        : episode;
    await _pinepodsAudioService.playPinepodsEpisode(
      pinepodsEpisode: resumeAt,
      resume: true,
    );
  }

  void dispose() {
    disconnect();
    devices.dispose();
    connected.dispose();
    lastCommandError.dispose();
  }
}
