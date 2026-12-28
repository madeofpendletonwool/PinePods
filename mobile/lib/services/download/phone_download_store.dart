import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/repository/sembast/sembast_database_service.dart';
import 'package:sembast/sembast.dart';

/// Why a download failed, in terms the user can act on.
enum DownloadProblem {
  gone,
  refused,
  hostError,
  unreachable,
  unsupported,
  notAudio,
  unknown;

  static DownloadProblem? named(Object? name) => values.where((p) => p.name == name).firstOrNull;
}

enum PhoneDownloadState { waiting, active, failed }

/// An episode on its way to the phone.
class PhoneDownload {
  PhoneDownload({
    required this.episode,
    required this.order,
    required this.batch,
    required this.expectedBytes,
    this.allowMobileData = false,
    this.automatic = false,
    this.state = PhoneDownloadState.waiting,
    this.taskId,
    this.problem,
    this.partial,
  });

  PinepodsEpisode episode;
  double order;
  final String batch;
  bool allowMobileData;
  final bool automatic;
  PhoneDownloadState state;
  String? taskId;
  DownloadProblem? problem;

  /// A half-finished file kept for when the download carries on.
  String? partial;

  int expectedBytes;

  // Only while the app runs.
  int receivedBytes = 0;
  int attempts = 0;
  int interruptions = 0;
  bool started = false;
  bool fromServer = false;
  bool skipServerCopy = false;
  bool refreshed = false;
  DateTime? retryAt;
  String? path;

  int get episodeId => episode.episodeId;
  String get guid => 'pinepods_${episode.episodeId}';
  String get group => groupOf(episode);

  /// By name: not every screen knows an episode's podcast id.
  static String groupOf(PinepodsEpisode episode) => episode.podcastName.trim().toLowerCase();

  double get progress => expectedBytes <= 0 ? 0 : (receivedBytes / expectedBytes).clamp(0.0, 1.0);
  int get remainingBytes => (expectedBytes - receivedBytes).clamp(0, expectedBytes);

  Map<String, Object?> toMap() => {
    'episode': episode.toJson(),
    'order': order,
    'batch': batch,
    'mobileData': allowMobileData,
    'automatic': automatic,
    'state': state.name,
    'taskId': taskId,
    'problem': problem?.name,
    'partial': partial,
    'expectedBytes': expectedBytes,
  };

  static PhoneDownload fromMap(Map<String, Object?> map) => PhoneDownload(
    episode: PinepodsEpisode.fromJson((map['episode'] as Map).cast<String, dynamic>()),
    order: (map['order'] as num).toDouble(),
    batch: map['batch'] as String? ?? '',
    allowMobileData: map['mobileData'] == true,
    automatic: map['automatic'] == true,
    state: PhoneDownloadState.values.where((s) => s.name == map['state']).firstOrNull ?? PhoneDownloadState.waiting,
    taskId: map['taskId'] as String?,
    problem: DownloadProblem.named(map['problem']),
    partial: map['partial'] as String?,
    expectedBytes: map['expectedBytes'] as int? ?? 0,
  );
}

/// What has arrived for one podcast since the queue was last empty.
class PodcastTally {
  PodcastTally(this.name, this.artwork, {this.done = 0, this.bytes = 0});

  final String name;
  final String artwork;
  int done;
  int bytes;
}

/// Everything about the queue that isn't one episode.
class PhoneDownloadStatus {
  bool paused = false;

  /// Whose episodes these are; ids mean something else on another server.
  String? account;
  final Map<String, PodcastTally> finished = {};

  Map<String, Object?> toMap() => {
    'paused': paused,
    'account': account,
    'finished': {
      for (final e in finished.entries)
        e.key: {'name': e.value.name, 'artwork': e.value.artwork, 'done': e.value.done, 'bytes': e.value.bytes},
    },
  };

  static PhoneDownloadStatus fromMap(Map<String, Object?>? map) {
    final status = PhoneDownloadStatus();
    if (map == null) return status;
    status
      ..paused = map['paused'] == true
      ..account = map['account'] as String?;
    for (final e in (map['finished'] as Map? ?? const {}).entries) {
      final t = (e.value as Map).cast<String, Object?>();
      status.finished[e.key as String] = PodcastTally(
        t['name'] as String? ?? '',
        t['artwork'] as String? ?? '',
        done: t['done'] as int? ?? 0,
        bytes: t['bytes'] as int? ?? 0,
      );
    }
    return status;
  }
}

/// Keeps the queue across restarts, in a file of its own: one small record per episode,
/// so a change rewrites that episode rather than all of them.
class PhoneDownloadStore {
  PhoneDownloadStore({DatabaseFactory? databaseFactory, String name = 'pinepods_downloads.db'})
    : _database = DatabaseService(name, version: 1, databaseFactory: databaseFactory);

  final DatabaseService _database;
  final _items = intMapStoreFactory.store('items');
  final _meta = stringMapStoreFactory.store('meta');

  Future<List<PhoneDownload>> load() async {
    final items = <PhoneDownload>[];
    for (final record in await _items.find(await _database.database)) {
      try {
        items.add(PhoneDownload.fromMap(record.value));
      } catch (_) {
        await _items.record(record.key).delete(await _database.database);
      }
    }
    return items..sort((a, b) => a.order.compareTo(b.order));
  }

  Future<void> save(Iterable<PhoneDownload> items) async {
    final db = await _database.database;
    await db.transaction((txn) async {
      for (final item in items) {
        await _items.record(item.episodeId).put(txn, item.toMap());
      }
    });
  }

  Future<void> remove(Iterable<int> episodeIds) async => _items.records(episodeIds).delete(await _database.database);

  Future<PhoneDownloadStatus> loadStatus() async =>
      PhoneDownloadStatus.fromMap(await _meta.record('status').get(await _database.database));

  Future<void> saveStatus(PhoneDownloadStatus status) async =>
      _meta.record('status').put(await _database.database, status.toMap());

  /// Bytes per second of audio, learned per podcast from finished downloads.
  Future<double?> rate(String group) async =>
      ((await _meta.record('rate-$group').get(await _database.database))?['rate'] as num?)?.toDouble();

  Future<void> learnRate(String group, double rate) async {
    final known = await this.rate(group);
    // Mostly the past: one odd episode shouldn't swing the estimate.
    await _meta.record('rate-$group').put(await _database.database, {
      'rate': known == null ? rate : known * 0.7 + rate * 0.3,
    });
  }
}
