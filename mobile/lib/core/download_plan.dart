// Which episodes a bulk download covers and what it will cost, kept free of
// Flutter and IO so it can be unit tested.
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';

/// From here on a batch needs a second, explicit confirmation.
const int largeBatchCount = 50;
const int largeBatchBytes = 5 * 1000 * 1000 * 1000;

/// Server downloads don't use the phone's space, but a long list still asks first.
const int serverConfirmCount = 10;

/// Space always left free on the phone.
const int spareBytes = 1000 * 1000 * 1000;

const int defaultLatestCount = 10;
const List<int> latestChoices = [5, 10, 25, 50];

/// 128 kbit/s, the most common rate for podcasts.
const int typicalAudioRate = 16000;

/// About 1.5 Mbit/s.
const int typicalVideoRate = 190000;

/// Stands in for episodes whose feed gives no length.
const int _assumedSeconds = 45 * 60;

enum DownloadScope { selection, latest, unplayed, dates, everything }

/// [episode]'s likely size. [rate] is the bytes per second this podcast's earlier
/// downloads turned out to have.
int estimateBytes(PinepodsEpisode episode, {double? rate}) {
  final seconds = episode.episodeDuration > 0 ? episode.episodeDuration : _assumedSeconds;
  return (seconds * (rate ?? (episode.isVideo ? typicalVideoRate : typicalAudioRate))).round();
}

DateTime? _published(PinepodsEpisode e) => DateTime.tryParse(e.episodePubDate);

/// The episodes [scope] covers, newest first. [from] and [to] are whole days.
List<PinepodsEpisode> episodesIn(
  DownloadScope scope,
  List<PinepodsEpisode> episodes, {
  int latest = defaultLatestCount,
  Set<int> selection = const {},
  DateTime? from,
  DateTime? to,
}) {
  final dates = {for (final e in episodes) e: _published(e)};
  final sorted = episodes.where((e) => e.episodeId > 0).toList()
    ..sort((a, b) {
      final (da, db) = (dates[a], dates[b]);
      if (da == null || db == null) return da == db ? 0 : (da == null ? 1 : -1);
      return db.compareTo(da);
    });
  switch (scope) {
    case DownloadScope.selection:
      return sorted.where((e) => selection.contains(e.episodeId)).toList();
    case DownloadScope.latest:
      return sorted.take(latest).toList();
    case DownloadScope.unplayed:
      return sorted.where((e) => !e.completed).toList();
    case DownloadScope.dates:
      if (from == null || to == null) return const [];
      final end = DateTime(to.year, to.month, to.day + 1);
      return sorted.where((e) {
        final date = dates[e]?.toLocal();
        return date != null && !date.isBefore(from) && date.isBefore(end);
      }).toList();
    case DownloadScope.everything:
      return sorted;
  }
}

/// What downloading a set of episodes means for this phone.
class DownloadPlan {
  final List<PinepodsEpisode> episodes;
  final int alreadyOnPhone;
  final int alreadyWaiting;

  /// Videos the server hasn't fetched, which can't be downloaded from anywhere else.
  final int unavailable;
  final int bytes;

  /// Free space once everything already waiting has arrived; null when unknown.
  final int? freeBytes;
  final double? _rate;

  const DownloadPlan._({
    required this.episodes,
    required this.alreadyOnPhone,
    required this.alreadyWaiting,
    required this.unavailable,
    required this.bytes,
    required this.freeBytes,
    double? rate,
  }) : _rate = rate;

  factory DownloadPlan.of(
    List<PinepodsEpisode> chosen, {
    Set<int> onPhone = const {},
    Set<int> waiting = const {},
    int? freeBytes,
    double? rate,
  }) {
    var alreadyOnPhone = 0, alreadyWaiting = 0, unavailable = 0, bytes = 0;
    final episodes = <PinepodsEpisode>[];
    for (final e in chosen) {
      if (onPhone.contains(e.episodeId)) {
        alreadyOnPhone++;
      } else if (waiting.contains(e.episodeId)) {
        alreadyWaiting++;
      } else if (e.isYoutube && !e.downloaded) {
        unavailable++;
      } else {
        episodes.add(e);
        bytes += estimateBytes(e, rate: rate);
      }
    }
    return DownloadPlan._(
      episodes: episodes,
      alreadyOnPhone: alreadyOnPhone,
      alreadyWaiting: alreadyWaiting,
      unavailable: unavailable,
      bytes: bytes,
      freeBytes: freeBytes,
      rate: rate,
    );
  }

  int get count => episodes.length;
  int get skipped => alreadyOnPhone + alreadyWaiting + unavailable;
  bool get isLarge => count >= largeBatchCount || bytes >= largeBatchBytes;

  /// How much would be missing if this were downloaded, with [spareBytes] kept free.
  int get shortBy {
    final free = freeBytes;
    if (free == null) return 0;
    final short = bytes + spareBytes - free;
    return short > 0 ? short : 0;
  }

  bool get fits => shortBy == 0;

  /// The newest of these episodes that fit on the phone.
  List<PinepodsEpisode> get fitting {
    final free = freeBytes;
    if (free == null) return episodes;
    var left = free - spareBytes;
    return episodes.takeWhile((e) => (left -= estimateBytes(e, rate: _rate)) >= 0).toList();
  }
}

/// [bytes] the way phones show storage: 640 MB, 3.8 GB, 38 GB.
String formatBytes(int bytes) {
  const units = ['B', 'kB', 'MB', 'GB', 'TB'];
  var value = bytes.toDouble();
  var unit = 0;
  while (value >= 999.5 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  final digits = unit >= 3 && value < 9.95 ? 1 : 0;
  final number = NumberFormat.decimalPatternDigits(decimalDigits: digits).format(value);
  return '$number ${units[unit]}';
}
