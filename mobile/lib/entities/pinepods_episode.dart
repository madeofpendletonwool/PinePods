import 'package:pinepods_mobile/core/date_utils.dart';

class PinepodsEpisode {
  final String podcastName;
  final String episodeTitle;
  final String episodePubDate;
  final String episodeDescription;
  final String episodeArtwork;
  final String episodeUrl;
  final int episodeDuration;
  final int? listenDuration;
  final int episodeId;
  final bool completed;
  final bool saved;
  final bool queued;
  final bool downloaded;
  final bool isYoutube;

  /// The feed says so. Not every endpoint and no older server does, so false means unknown.
  final bool isVideo;
  final int? podcastId;
  final String? listenDate;
  final String? saveDate;

  /// The user hid the episode. Older servers don't say.
  final bool hidden;

  /// Ad detection has run for this episode. Older servers don't say.
  final bool adsDetected;

  /// Ad ranges ad detection found, skipped or not.
  final int adsFound;

  /// Ad ranges the player skips for this user (active or confirmed).
  final int adCount;

  /// Seconds those skipped ranges cover.
  final double adSeconds;

  /// Ad ranges waiting for the user to confirm or deny them.
  final int adsPending;

  /// Length of the audio copy the ads were found on, when the transcript recorded it.
  final double? audioDuration;

  /// Absolute path to a locally-cached copy of [episodeArtwork], if one was
  /// downloaded alongside the audio. Lets the artwork render with no network
  /// (offline). Null for server/streamed episodes.
  final String? localImagePath;

  PinepodsEpisode({
    required this.podcastName,
    required this.episodeTitle,
    required this.episodePubDate,
    required this.episodeDescription,
    required this.episodeArtwork,
    required this.episodeUrl,
    required this.episodeDuration,
    this.listenDuration,
    required this.episodeId,
    required this.completed,
    required this.saved,
    required this.queued,
    required this.downloaded,
    required this.isYoutube,
    this.isVideo = false,
    this.podcastId,
    this.listenDate,
    this.saveDate,
    this.localImagePath,
    this.hidden = false,
    this.adsDetected = false,
    this.adsFound = 0,
    this.adCount = 0,
    this.adSeconds = 0,
    this.adsPending = 0,
    this.audioDuration,
  });

  factory PinepodsEpisode.fromJson(Map<String, dynamic> json) {
    return PinepodsEpisode(
      podcastName: json['Podcastname'] ?? json['podcastname'] ?? '',
      episodeTitle: json['Episodetitle'] ?? json['episodetitle'] ?? '',
      episodePubDate: json['Episodepubdate'] ?? json['episodepubdate'] ?? '',
      episodeDescription: json['Episodedescription'] ?? json['episodedescription'] ?? '',
      episodeArtwork: json['Episodeartwork'] ?? json['episodeartwork'] ?? '',
      episodeUrl: json['Episodeurl'] ?? json['episodeurl'] ?? '',
      episodeDuration: json['Episodeduration'] ?? json['episodeduration'] ?? 0,
      listenDuration: json['Listenduration'] ?? json['listenduration'],
      episodeId: json['Episodeid'] ?? json['episodeid'] ?? 0,
      completed: json['Completed'] ?? json['completed'] ?? false,
      saved: json['Saved'] ?? json['saved'] ?? false,
      queued: json['Queued'] ?? json['queued'] ?? false,
      downloaded: json['Downloaded'] ?? json['downloaded'] ?? false,
      isYoutube: json['Is_youtube'] ?? json['is_youtube'] ?? false,
      isVideo: json['is_video'] == true,
      podcastId: json['Podcastid'] ?? json['podcastid'],
      listenDate: json['listendate'],
      saveDate: json['savedate'],
      hidden: json['hidden'] == true,
      adsDetected: json['ads_detected'] == true,
      adsFound: (json['ads_found'] as num?)?.toInt() ?? 0,
      adCount: (json['ad_count'] as num?)?.toInt() ?? 0,
      adSeconds: (json['ad_seconds'] as num?)?.toDouble() ?? 0,
      adsPending: (json['ads_pending'] as num?)?.toInt() ?? 0,
      audioDuration: (json['audio_duration'] as num?)?.toDouble(),
    );
  }

  /// A copy that resumes from [listenDuration] seconds (e.g. a cross-device
  /// handoff carrying the source's live position instead of the stored one).
  PinepodsEpisode withListenDuration(int? listenDuration) {
    return PinepodsEpisode(
      podcastName: podcastName,
      episodeTitle: episodeTitle,
      episodePubDate: episodePubDate,
      episodeDescription: episodeDescription,
      episodeArtwork: episodeArtwork,
      episodeUrl: episodeUrl,
      episodeDuration: episodeDuration,
      listenDuration: listenDuration,
      episodeId: episodeId,
      completed: completed,
      saved: saved,
      queued: queued,
      downloaded: downloaded,
      isYoutube: isYoutube,
      isVideo: isVideo,
      podcastId: podcastId,
      listenDate: listenDate,
      saveDate: saveDate,
      localImagePath: localImagePath,
      hidden: hidden,
      adsDetected: adsDetected,
      adsFound: adsFound,
      adCount: adCount,
      adSeconds: adSeconds,
      adsPending: adsPending,
      audioDuration: audioDuration,
    );
  }

  Map<String, dynamic> toJson() {
    return {
      'podcastname': podcastName,
      'episodetitle': episodeTitle,
      'episodepubdate': episodePubDate,
      'episodedescription': episodeDescription,
      'episodeartwork': episodeArtwork,
      'episodeurl': episodeUrl,
      'episodeduration': episodeDuration,
      'listenduration': listenDuration,
      'episodeid': episodeId,
      'completed': completed,
      'saved': saved,
      'queued': queued,
      'downloaded': downloaded,
      'is_youtube': isYoutube,
      'is_video': isVideo,
      'podcastid': podcastId,
      'ads_detected': adsDetected,
      'ads_found': adsFound,
      'ad_count': adCount,
      'ad_seconds': adSeconds,
      'ads_pending': adsPending,
      'audio_duration': audioDuration,
    };
  }

  /// Format duration from seconds to MM:SS or HH:MM:SS
  String get formattedDuration {
    if (episodeDuration <= 0) return '0:00';
    
    final hours = episodeDuration ~/ 3600;
    final minutes = (episodeDuration % 3600) ~/ 60;
    final seconds = episodeDuration % 60;
    
    if (hours > 0) {
      return '${hours.toString().padLeft(1, '0')}:${minutes.toString().padLeft(2, '0')}:${seconds.toString().padLeft(2, '0')}';
    } else {
      return '${minutes.toString().padLeft(1, '0')}:${seconds.toString().padLeft(2, '0')}';
    }
  }

  /// Get progress percentage (0-100)
  double get progressPercentage {
    if (episodeDuration <= 0 || listenDuration == null) return 0.0;
    return (listenDuration! / episodeDuration * 100).clamp(0.0, 100.0);
  }

  /// Check if episode has been started (has some listen duration)
  bool get isStarted {
    return listenDuration != null && listenDuration! > 0;
  }

  /// Format listen duration from seconds to MM:SS or HH:MM:SS
  String get formattedListenDuration {
    if (listenDuration == null || listenDuration! <= 0) return '0:00';
    
    final duration = listenDuration!;
    final hours = duration ~/ 3600;
    final minutes = (duration % 3600) ~/ 60;
    final seconds = duration % 60;
    
    if (hours > 0) {
      return '${hours.toString().padLeft(1, '0')}:${minutes.toString().padLeft(2, '0')}:${seconds.toString().padLeft(2, '0')}';
    } else {
      return '${minutes.toString().padLeft(1, '0')}:${seconds.toString().padLeft(2, '0')}';
    }
  }

  /// Format the publish date to a more readable format.
  ///
  /// Uses device-local calendar dates so "Today" snaps to local midnight (see
  /// [relativePubDateLabel] in core/date_utils.dart).
  String get formattedPubDate => relativePubDateLabel(episodePubDate);
}