import 'package:pinepods_mobile/entities/episode.dart';

/// What episodes come as, by file extension.
const _typesByExtension = {
  '.mp3': 'audio/mpeg',
  '.m4a': 'audio/mp4',
  '.mp4': 'video/mp4',
  '.m4v': 'video/mp4',
  '.mov': 'video/quicktime',
};

/// The extension of [url]. Not always in its last segment: tracking services wrap one
/// address in another.
String? _extensionOf(String? url) {
  final segments = Uri.tryParse(url ?? '')?.pathSegments ?? const <String>[];
  for (final segment in segments.reversed) {
    for (final extension in _typesByExtension.keys) {
      if (segment.toLowerCase().endsWith(extension)) return extension;
    }
  }
  return null;
}

/// What an episode streamed from the user's server really is, when that isn't MP3.
///
/// The server keeps every download as `.mp3` and serves it as such. ExoPlayer looks at the
/// contents, but AVPlayer believes it: it can't play an M4A then, nor find an MP4's video.
String? serverStreamType(Episode episode) =>
    streamTypeAt(episode.contentUrl, feedUrl: episode.link, isVideo: episode.isVideo);

/// The same for an episode streamed from [address], which is at [feedUrl] in its feed.
String? streamTypeAt(String? address, {required String? feedUrl, required bool isVideo}) {
  final url = Uri.tryParse(address ?? '');
  if (url == null || !url.path.contains('/api/data/stream/') || url.queryParameters['type'] == 'youtube') return null;
  final extension = _extensionOf(feedUrl) ?? (isVideo ? '.mp4' : null);
  return extension == '.mp3' ? null : _typesByExtension[extension];
}

/// The extension to keep a download of [episode] under, or null when its address says
/// nothing about what it is. AVPlayer goes by the extension of a file.
String? downloadExtension(Episode episode) =>
    _extensionOf(episode.contentUrl) ?? (episode.isVideo ? '.mp4' : null);

/// The same from what the host says it is sending, for addresses that don't tell.
String? extensionForContentType(String? type) => switch (type) {
      'audio/mpeg' || 'audio/mp3' || 'audio/mpeg3' || 'audio/x-mpeg' => '.mp3',
      'audio/mp4' || 'audio/x-m4a' || 'audio/m4a' || 'audio/aac' => '.m4a',
      'video/mp4' || 'video/x-m4v' => '.mp4',
      'video/quicktime' => '.mov',
      _ => null,
    };
