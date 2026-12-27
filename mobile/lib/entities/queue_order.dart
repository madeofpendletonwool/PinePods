import 'package:pinepods_mobile/entities/pinepods_episode.dart';

/// An order the server can put the queue in.
enum QueueOrder {
  shuffle('shuffle'),
  smartShuffle('smart_shuffle'),
  newestFirst('date_desc'),
  oldestFirst('date_asc'),
  shortestFirst('duration_asc'),
  longestFirst('duration_desc'),

  /// Podcasts with a higher priority first, otherwise in their current order.
  byPriority('priority'),

  /// Each podcast's episodes together, otherwise in their current order.
  byPodcast('current');

  const QueueOrder(this.apiName);

  final String apiName;
}

/// Listening time left in [episodes] at normal speed: finished episodes don't count and
/// started ones count what's left. [playing] is the loaded episode, whose position is newer
/// than the listed one.
Duration queueTimeLeft(
  Iterable<PinepodsEpisode> episodes, {
  ({int episodeId, bool isYoutube, Duration position})? playing,
}) {
  var seconds = 0;
  for (final e in episodes) {
    if (e.completed) continue;
    final heard = playing != null && playing.episodeId == e.episodeId && playing.isYoutube == e.isYoutube
        ? playing.position.inSeconds
        : e.listenDuration ?? 0;
    final left = e.episodeDuration - heard;
    if (left > 0) seconds += left;
  }
  return Duration(seconds: seconds);
}
