// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/state/queue_event_state.dart';
import 'package:rxdart/rxdart.dart';

enum AudioState {
  none,
  buffering,
  starting,
  playing,
  pausing,
  stopped,
  error,
}

class PositionState {
  Duration position;
  late Duration length;
  late int percentage;
  Episode? episode;
  final bool buffering;

  /// How far ahead of the start the player has audio loaded.
  final Duration buffered;

  /// A live stream: it has no length and no place to come back to.
  final bool live;

  PositionState({
    required this.position,
    required this.length,
    required this.percentage,
    this.episode,
    this.buffering = false,
    this.buffered = Duration.zero,
    this.live = false,
  });

  PositionState.emptyState()
      : position = const Duration(seconds: 0),
        length = const Duration(seconds: 0),
        percentage = 0,
        buffering = false,
        buffered = Duration.zero,
        live = false;
}

/// What the player knows about the picture of the playing episode.
class VideoState {
  /// Null until the player has looked into the episode.
  final bool? hasVideo;

  /// Size to show it at, or 0 while that isn't known.
  final int width;
  final int height;

  /// Degrees its frames have to be turned clockwise, where the texture doesn't do that.
  final int rotation;

  const VideoState({required bool this.hasVideo, this.width = 0, this.height = 0, this.rotation = 0});

  const VideoState.unknown()
      : hasVideo = null,
        width = 0,
        height = 0,
        rotation = 0;

  double get aspectRatio => width > 0 && height > 0 ? width / height : 16 / 9;

  bool get isPortrait => aspectRatio < 1;

  @override
  bool operator ==(Object other) =>
      other is VideoState &&
      other.hasVideo == hasVideo &&
      other.width == width &&
      other.height == height &&
      other.rotation == rotation;

  @override
  int get hashCode => Object.hash(hasVideo, width, height, rotation);
}

/// This class defines the audio playback options supported by Pinepods.
///
/// The implementing classes will then handle the specifics for the platform we are running on.
abstract class AudioPlayerService {
  /// Play a new episode, resuming at [Episode.position] when [resume] is set.
  /// [playbackSpeed] is a session override (e.g. per podcast) that isn't saved
  /// as the user's default.
  Future<void> playEpisode({required Episode episode, bool resume = true, double? playbackSpeed});

  /// Apply details that arrive after playback started (chapters, people,
  /// transcript links) to the playing episode, if it is still [guid].
  void updateNowPlayingDetails(String guid, void Function(Episode episode) update);

  /// Look up a locally-downloaded copy of a PinePods episode by its server
  /// episode id. Returns the stored [Episode] (carrying filepath/filename) if a
  /// completed download exists, otherwise null. Used to prefer the on-disk file
  /// over streaming when playing.
  Future<Episode?> findDownloadedEpisode(int episodeId);

  /// Resume playing of current episode
  Future<void> play();

  /// Stop playing of current episode. Set update to false to stop
  /// playback without saving any episode or positional updates.
  Future<void> stop();

  /// Pause the current episode.
  Future<void> pause();

  /// Rewind the current episode by pre-set number of seconds.
  Future<void> rewind();

  /// Fast forward the current episode by pre-set number of seconds.
  Future<void> fastForward();

  /// Seek to the specified position within the current episode.
  Future<void> seek({required int position});

  /// Call when the app is resumed to re-establish the audio service.
  Future<Episode?> resume();

  /// Add an episode to the playback queue
  Future<void> addUpNextEpisode(Episode episode);

  /// Remove an episode from the playback queue if it exists
  Future<bool> removeUpNextEpisode(Episode episode);

  /// Remove an episode from the playback queue if it exists
  Future<bool> moveUpNextEpisode(Episode episode, int oldIndex, int newIndex);

  /// Empty the up next queue
  Future<void> clearUpNext();

  /// Call when the app is about to be suspended.
  Future<void> suspend();

  /// Use persist: false for podcast overrides that must not change the user's default.
  Future<void> setPlaybackSpeed(double speed, {bool persist = true});

  /// Call to toggle trim silence.
  Future<void> trimSilence(bool trim);

  /// Apply the server-detected skip ranges for the *current* episode without
  /// changing the global user preference (#727 silence per-podcast override,
  /// #790 ad-skip). Ranges are lists of {'start': seconds, 'end': seconds}.
  ///
  /// - [silenceEnabled] / [silenceRanges]: on Android enables the native
  ///   ExoPlayer skip-silence DSP; on iOS the silence ranges are seeked past.
  /// - [adRanges]: ad segments the server resolved as skippable for this user.
  ///   On both platforms these are range-seeked (Android uses a position poll,
  ///   iOS its kind-agnostic seek observer).
  Future<void> applyEpisodeSkipSegments({
    required bool silenceEnabled,
    required List<Map<String, double>> silenceRanges,
    required List<Map<String, double>> adRanges,
  });

  /// Call to toggle trim silence.
  Future<void> volumeBoost(bool boost);

  void sleep(Sleep sleep);

  /// Whether "shake to continue" works on this phone.
  Future<bool> canShake();

  /// While on, a shake only vibrates, to try the settings. They are read each time this is called.
  void tryShake(bool on);

  void setPlaylistContext(int? playlistId);

  /// Whether another episode is likely to start when the current one ends. Android then keeps
  /// the app awake while the next one is found; otherwise it lets go at once.
  void expectNextEpisode(bool expected);

  Episode? nowPlaying;

  /// Event listeners
  /// Only emits when the state actually changes.
  ValueStream<AudioState>? playingState;

  /// Speed the current episode plays at, including a per-podcast override.
  ValueStream<double>? playbackSpeed;
  ValueStream<PositionState>? playPosition;

  /// Whether the playing episode has a video to show.
  ValueStream<VideoState>? videoState;
  ValueStream<Episode?>? episodeEvent;
  Stream<int>? playbackError;
  Stream<QueueListState>? queueState;
  Stream<Sleep>? sleepStream;
}
