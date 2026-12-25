import 'package:flutter/foundation.dart';

enum NoteItem { episode, video, podcast }

/// What a listening note is attached to.
@immutable
class NoteTarget {
  final NoteItem item;
  final int id;

  const NoteTarget(this.item, this.id);

  const NoteTarget.episode(this.id, {bool isYoutube = false}) : item = isYoutube ? NoteItem.video : NoteItem.episode;

  const NoteTarget.podcast(this.id) : item = NoteItem.podcast;

  bool get isPodcast => item == NoteItem.podcast;
  bool get isYoutube => item == NoteItem.video;

  @override
  bool operator ==(Object other) => other is NoteTarget && other.item == item && other.id == id;

  @override
  int get hashCode => Object.hash(item, id);
}

/// A private mark ([start] only), highlight ([start] and [end]) or note on a whole episode or
/// podcast (neither). Times are in seconds.
@immutable
class ListeningNote {
  /// The server's id; null while the note waits to be sent.
  final int? id;

  /// Chosen by the app that made it, so sending it twice adds it once.
  final String clientId;
  final NoteItem item;
  final int? episodeId;
  final int? podcastId;
  final double? start;
  final double? end;
  final String text;
  final String? episodeTitle;
  final String? podcastName;
  final String? artwork;

  /// Whether the episode or podcast is still on the server.
  final bool available;

  /// The words of the transcript around the note, when there is one.
  final String? transcript;

  /// Set when the highlight is a clip.
  final String? title;
  final ClipShare? share;

  /// Sharing it has to be confirmed.
  final bool privateFeed;

  const ListeningNote({
    this.id,
    required this.clientId,
    required this.item,
    this.episodeId,
    this.podcastId,
    this.start,
    this.end,
    this.text = '',
    this.episodeTitle,
    this.podcastName,
    this.artwork,
    this.available = true,
    this.transcript,
    this.title,
    this.share,
    this.privateFeed = false,
  });

  bool get pending => id == null;
  bool get isTimed => start != null;
  bool get isHighlight => start != null && end != null;
  bool get isClip => title != null;

  NoteTarget? get target {
    final id = item == NoteItem.podcast ? podcastId : episodeId;
    return id == null ? null : NoteTarget(item, id);
  }

  factory ListeningNote.fromJson(Map<String, dynamic> json) {
    double? seconds(String key) => (json[key] as num?)?.toDouble();
    return ListeningNote(
      id: (json['note_id'] as num?)?.toInt(),
      clientId: json['client_id'] as String? ?? '',
      item: NoteItem.values.firstWhere((i) => i.name == json['item'], orElse: () => NoteItem.episode),
      episodeId: (json['episode_id'] as num?)?.toInt(),
      podcastId: (json['podcast_id'] as num?)?.toInt(),
      start: seconds('start'),
      end: seconds('end'),
      text: json['text'] as String? ?? '',
      episodeTitle: json['episode_title'] as String?,
      podcastName: json['podcast_name'] as String?,
      artwork: json['artwork'] as String?,
      available: json['available'] as bool? ?? true,
      transcript: json['transcript'] as String?,
      title: json['title'] as String?,
      share: json['share'] is Map ? ClipShare.fromJson((json['share'] as Map).cast<String, dynamic>()) : null,
      privateFeed: json['private_feed'] as bool? ?? false,
    );
  }

  bool matches(String search) {
    final needle = search.trim().toLowerCase();
    return needle.isEmpty ||
        [text, title, episodeTitle, podcastName].any((s) => (s ?? '').toLowerCase().contains(needle));
  }
}

/// A clip's public link.
@immutable
class ClipShare {
  final String path;

  /// The full address, when the server knows its own.
  final String? url;
  final DateTime? expiresAt;

  const ClipShare({required this.path, this.url, this.expiresAt});

  factory ClipShare.fromJson(Map<String, dynamic> json) {
    final expires = (json['expires_at'] as num?)?.toInt();
    return ClipShare(
      path: json['path'] as String? ?? '',
      url: json['url'] as String?,
      expiresAt: expires == null ? null : DateTime.fromMillisecondsSinceEpoch(expires * 1000),
    );
  }

  bool get isLive => expiresAt == null || expiresAt!.isAfter(DateTime.now());

  String address(String server) => url ?? '${server.replaceAll(RegExp(r'/+$'), '')}$path';
}

/// One line of a transcript, in seconds of the episode.
typedef ClipLine = ({double start, double end, String text});

/// The clip after a line is tapped: it grows to a line outside, or its nearer end moves in.
({double start, double end}) clipWithLine(double start, double end, ClipLine line) {
  if (line.start < start) return (start: line.start, end: end);
  if (line.end > end || line.start - start >= end - line.end) return (start: start, end: line.end);
  return (start: line.start, end: end);
}

/// [start] moved back to the beginning of the line being said then.
double toLineStart(double start, List<ClipLine> lines) {
  for (final line in lines) {
    if (line.start <= start && start < line.end) return line.start;
  }
  return start;
}

class NotesPage {
  final List<ListeningNote> notes;
  final int total;

  /// The server can make clips; older ones don't say.
  final bool clips;

  const NotesPage({required this.notes, required this.total, this.clips = false});
}

/// `M:SS`, or `H:MM:SS` from an hour on.
String formatNoteTime(double seconds) {
  final s = seconds.floor();
  final mm = (s % 3600) ~/ 60, ss = (s % 60).toString().padLeft(2, '0');
  return s >= 3600 ? '${s ~/ 3600}:${mm.toString().padLeft(2, '0')}:$ss' : '$mm:$ss';
}

/// [seconds] for a text field, keeping a tenth when there is one so an unedited field changes nothing.
String editableNoteTime(double seconds) {
  final tenths = (seconds * 10).round();
  final whole = formatNoteTime(tenths / 10);
  return tenths % 10 == 0 ? whole : '$whole.${tenths % 10}';
}

/// `1:02:03`, `62:03` or `90` as seconds; null when it isn't a time.
double? parseNoteTime(String text) {
  final parts = text.trim().split(':');
  if (parts.length > 3) return null;
  var total = 0.0;
  for (final part in parts) {
    final value = double.tryParse(part.trim());
    if (value == null || !value.isFinite || value < 0) return null;
    total = total * 60 + value;
  }
  return total;
}
