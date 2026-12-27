import 'package:pinepods_mobile/entities/pinepods_episode.dart';

/// An episode the server found behind a link. All of it comes from someone else's page, so it is
/// only ever shown as plain text.
class LinkedEpisode {
  final String title;
  final String? podcastTitle;
  final String? description;
  final String? artworkUrl;
  final String audioUrl;
  final int? duration;
  final String? pubDate;
  final bool isVideo;

  /// Null for an episode that is in no podcast feed.
  final String? feedUrl;
  final String? pageUrl;

  const LinkedEpisode({
    required this.title,
    required this.audioUrl,
    this.podcastTitle,
    this.description,
    this.artworkUrl,
    this.duration,
    this.pubDate,
    this.isVideo = false,
    this.feedUrl,
    this.pageUrl,
  });

  factory LinkedEpisode.fromJson(Map<String, dynamic> json) => LinkedEpisode(
        title: json['title'] as String? ?? '',
        audioUrl: json['audio_url'] as String? ?? '',
        podcastTitle: json['podcast_title'] as String?,
        description: json['description'] as String?,
        artworkUrl: json['artwork_url'] as String?,
        duration: (json['duration'] as num?)?.toInt(),
        pubDate: json['pub_date'] as String?,
        isVideo: json['is_video'] as bool? ?? false,
        feedUrl: json['feed_url'] as String?,
        pageUrl: json['page_url'] as String?,
      );

  Map<String, dynamic> toJson() => {
        'title': title,
        'audio_url': audioUrl,
        'podcast_title': podcastTitle,
        'description': description,
        'artwork_url': artworkUrl,
        'duration': duration,
        'pub_date': pubDate,
        'is_video': isVideo,
        'page_url': pageUrl,
      };

  /// This episode with the ids the server gave it.
  PinepodsEpisode asEpisode({required int episodeId, required int podcastId}) => PinepodsEpisode(
        podcastName: podcastTitle ?? '',
        episodeTitle: title,
        episodePubDate: pubDate ?? '',
        episodeDescription: description ?? '',
        episodeArtwork: artworkUrl ?? '',
        episodeUrl: audioUrl,
        episodeDuration: duration ?? 0,
        episodeId: episodeId,
        completed: false,
        saved: false,
        queued: false,
        downloaded: false,
        isYoutube: false,
        podcastId: podcastId,
      );
}

/// Why a link gave nothing.
enum LinkProblem { invalid, blocked, unreachable, oldServer, failed }

/// What a link leads to: one episode, a podcast's newest episodes to pick from, or nothing.
class LinkResult {
  final List<LinkedEpisode> episodes;
  final bool isPodcast;
  final LinkProblem? problem;

  const LinkResult({this.episodes = const [], this.isPodcast = false, this.problem});

  factory LinkResult.fromJson(Map<String, dynamic> json) => LinkResult(
        episodes: [
          for (final e in json['episodes'] as List? ?? const [])
            if (e is Map<String, dynamic>) LinkedEpisode.fromJson(e),
        ],
        isPodcast: json['kind'] == 'podcast',
        problem: switch (json['problem']) {
          null => null,
          'invalid' => LinkProblem.invalid,
          'blocked' => LinkProblem.blocked,
          _ => LinkProblem.unreachable,
        },
      );
}
