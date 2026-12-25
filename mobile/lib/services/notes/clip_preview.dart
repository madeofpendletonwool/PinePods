import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:pinepods_mobile/core/media_type.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';

/// Where an episode's sound is: a file on this device or an address, and what it is when the
/// server says something else.
typedef ClipSource = ({String url, bool isLocal, String? mimeType});

/// Plays just the stretch of a clip, in a small native player of its own. The episode in the big
/// player pauses meanwhile and carries on afterwards, at the position it had.
class ClipPreview extends ChangeNotifier {
  ClipPreview({Future<ClipSource?> Function(ListeningNote, AudioPlayerService)? source})
      : _sourceOf = source ?? findSource {
    _channel.setMethodCallHandler(_onNative);
  }

  static final ClipPreview instance = ClipPreview();
  static const _channel = MethodChannel('com.pinepods/clip_preview');

  final Future<ClipSource?> Function(ListeningNote, AudioPlayerService) _sourceOf;
  AudioPlayerService? _paused;
  StreamSubscription<AudioState>? _watch;
  int _run = 0;

  /// Called when a clip can't be played.
  VoidCallback? _onFailed;

  /// The clip being played, by client id, and where it is in seconds of the episode.
  String? get playing => _playing;
  String? _playing;
  double get position => _position;
  double _position = 0;

  double? positionOf(ListeningNote clip) => clip.clientId == _playing ? _position : null;

  static bool _isOn(AudioState? state) =>
      state == AudioState.playing || state == AudioState.buffering || state == AudioState.starting;

  Future<void> play(ListeningNote clip, double start, double end, AudioPlayerService player,
      {VoidCallback? onFailed}) async {
    // The episode stays paused from one clip to the next.
    await _stop(resume: false);
    final run = ++_run;
    _playing = clip.clientId;
    _position = start;
    _onFailed = onFailed;
    notifyListeners();
    try {
      final source = await _sourceOf(clip, player);
      if (run != _run) return;
      if (source == null) return await _end(failed: true);
      if (_isOn(player.playingState?.valueOrNull)) {
        _paused = player;
        await player.pause();
      }
      if (run != _run) return;
      // Whoever starts the episode again doesn't want to hear both.
      var quiet = false;
      _watch = player.playingState?.listen((state) {
        if (!_isOn(state)) {
          quiet = true;
        } else if (quiet) {
          _paused = null;
          unawaited(stop());
        }
      });
      await _channel.invokeMethod<void>('play', {
        'url': source.url,
        'isLocal': source.isLocal,
        'mimeType': source.mimeType,
        'start': start,
        'end': end,
      });
    } catch (_) {
      if (run == _run) await _end(failed: true);
    }
  }

  Future<void> stop() => _stop();

  Future<void> _stop({bool resume = true}) async {
    if (_playing == null) return;
    final native = _channel.invokeMethod<void>('stop').catchError((_) {});
    await _end(resume: resume);
    await native;
  }

  Future<void> _end({bool failed = false, bool resume = true}) async {
    _run++;
    _playing = null;
    unawaited(_watch?.cancel());
    _watch = null;
    final paused = resume ? _paused : null, onFailed = _onFailed;
    if (resume) _paused = null;
    _onFailed = null;
    notifyListeners();
    if (failed) onFailed?.call();
    await paused?.play();
  }

  Future<void> _onNative(MethodCall call) async {
    if (_playing == null) return;
    switch (call.method) {
      case 'position':
        _position = (call.arguments as num).toDouble();
        notifyListeners();
      case 'ended':
        await _end();
      case 'interrupted':
        // Headphones pulled out, a call or another app: the episode stays quiet too.
        _paused = null;
        await _end();
      case 'failed':
        await _end(failed: true);
    }
  }

  /// The episode in the player as it plays there, a download on this device, the server's copy or
  /// the feed's audio.
  static Future<ClipSource?> findSource(ListeningNote clip, AudioPlayerService player) async {
    final target = clip.target, audio = GlobalServices.pinepodsAudioService, service = GlobalServices.pinepodsService;
    if (target == null || target.isPodcast || audio == null || service == null) return null;
    ClipSource? at(String? url, [String? mimeType]) => url == null || url.isEmpty
        ? null
        : (url: url, isLocal: !url.contains('://'), mimeType: url.contains('://') ? mimeType : null);

    final native = player is NativeAudioPlayerService ? player : null;
    final current = player.nowPlaying;
    if (native != null && current != null && audio.currentEpisodeId == target.id && audio.isYoutube == target.isYoutube) {
      return at(await native.sourceOf(current), serverStreamType(current));
    }
    if (native != null && !target.isYoutube) {
      final download = await player.findDownloadedEpisode(target.id);
      if (download != null) return at(await native.sourceOf(download));
    }
    final userId = GlobalServices.offlineActionQueue?.settingsService.pinepodsUserId;
    if (userId == null) return null;
    final episode = await service.getEpisodeMetadata(target.id, userId, isYoutube: target.isYoutube);
    if (episode == null) return null;
    final onServer = target.isYoutube || episode.downloaded || episode.episodeUrl.startsWith('local://');
    if (!onServer) return at(episode.episodeUrl);
    final stream = service.getStreamUrl(target.id, userId, isYoutube: target.isYoutube, isLocal: true);
    return at(stream, streamTypeAt(stream, feedUrl: episode.episodeUrl, isVideo: episode.isVideo));
  }
}
