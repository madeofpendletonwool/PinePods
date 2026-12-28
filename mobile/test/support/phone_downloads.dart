// A download queue with everything around it faked: the downloader, the phone's space and
// its network. Files are real, in a temporary folder.

import 'dart:async';
import 'dart:io';

import 'package:path/path.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/repository/sembast/sembast_repository.dart';
import 'package:pinepods_mobile/services/download/download_device.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:sembast/sembast_memory.dart';

PinepodsEpisode downloadable(
  int id, {
  int day = 1,
  int seconds = 600,
  bool completed = false,
  bool youtube = false,
  bool downloaded = false,
  String podcast = 'Some Podcast',
  String? title,
}) => PinepodsEpisode(
  podcastName: podcast,
  episodeTitle: title ?? 'Episode $id',
  episodePubDate: DateTime.utc(2024).add(Duration(days: day, hours: 12)).toIso8601String(),
  episodeDescription: '',
  episodeArtwork: '',
  episodeUrl: 'https://example.com/$id.mp3',
  episodeDuration: seconds,
  episodeId: id,
  completed: completed,
  saved: false,
  queued: false,
  downloaded: downloaded,
  isYoutube: youtube,
  podcastId: 7,
);

class FakeDownloadService implements DownloadService {
  FakeDownloadService(this.repository, this.directory);

  final SembastRepository repository;
  final Directory directory;
  final _updates = StreamController<DownloadProgress>.broadcast();

  /// Episode ids in the order they were started, and what each was started with.
  final List<int> started = [];
  final Map<int, String?> urls = {};
  final Map<int, bool> mobileData = {};
  final List<String> cancelled = [];
  final Set<String> running = {};
  final Map<int, DownloadProblem> refuse = {};
  int most = 0;
  int _task = 0;
  final Map<int, String> _tasks = {};

  static int idOf(String guid) => int.parse(guid.split('_')[1]);

  @override
  Future<StartedDownload> start(Episode episode, {bool allowMobileData = true, bool resume = false}) async {
    final id = idOf(episode.guid);
    started.add(id);
    urls[id] = episode.downloadUrl ?? episode.contentUrl;
    mobileData[id] = allowMobileData;
    await Future<void>.delayed(Duration.zero);
    if (refuse[id] case final problem?) throw DownloadStartException(problem);
    final taskId = 'task-${_task++}';
    episode
      ..filepath = directory.path
      ..filename = '$id.mp3'
      ..downloadTaskId = taskId
      ..downloadState = DownloadState.downloading;
    await repository.saveEpisode(episode);
    _tasks[id] = taskId;
    running.add(taskId);
    if (running.length > most) most = running.length;
    return (taskId: taskId, path: join(directory.path, '$id.mp3'));
  }

  File file(int id) => File(join(directory.path, '$id.mp3'));

  void progress(int id, int received, int total) => _updates.add(
    DownloadProgress(
      _tasks[id]!,
      received * 100 ~/ total,
      DownloadState.downloading,
      receivedBytes: received,
      totalBytes: total,
    ),
  );

  Future<void> finish(int id, {String content = 'ID3 audio', DownloadState state = DownloadState.downloaded}) async {
    await file(id).writeAsString(content);
    final row = (await repository.findEpisodeByGuid('pinepods_$id'))!
      ..downloadState = state
      ..downloadPercentage = 100;
    await repository.saveEpisode(row);
    running.remove(_tasks[id]);
    _updates.add(DownloadProgress(_tasks[id]!, 100, DownloadState.downloaded));
  }

  void end(int id, DownloadState state, {int? httpStatus}) {
    running.remove(_tasks[id]);
    _updates.add(DownloadProgress(_tasks[id]!, 0, state, httpStatus: httpStatus));
  }

  @override
  Stream<DownloadProgress> get updates => _updates.stream;

  @override
  Future<void> cancel(String taskId, {bool keepPartial = false}) async {
    cancelled.add(taskId);
    running.remove(taskId);
  }

  @override
  Future<Set<String>> runningTasks() async => {...running};

  @override
  Future<bool> downloadEpisode(Episode episode) async => true;

  @override
  Future<Episode?> findEpisodeByTaskId(String taskId) => repository.findEpisodeByTaskId(taskId);

  @override
  void dispose() => _updates.close();
}

/// The phone around the queue; change it and call [changed].
class FakePhone {
  FakePhone() {
    service = FakeDownloadService(repository, directory);
  }

  final Directory directory = Directory.systemTemp.createTempSync('phone_downloads');
  final SembastRepository repository = SembastRepository(
    cleanup: false,
    databaseName: 'test.db',
    databaseFactory: newDatabaseFactoryMemory(),
  );
  final DatabaseFactory storeFactory = newDatabaseFactoryMemory();
  late final FakeDownloadService service;
  final _changes = StreamController<void>.broadcast();

  int? free = 100 * 1000 * 1000 * 1000;
  NetworkKind network = NetworkKind.wifi;
  AppSettings settings = AppSettings.sensibleDefaults().copyWith(
    pinepodsServer: 'https://pods.test',
    pinepodsUserId: 1,
  );
  String? Function(PinepodsEpisode) serverUrl = (_) => null;
  Future<PinepodsEpisode?> Function(PinepodsEpisode)? refresh;
  DownloadProblem probe = DownloadProblem.unknown;
  Duration retryDelay = Duration.zero;
  final List<String> notifications = [];
  final List<String> unwanted = [];
  final List<int> arrived = [];

  void changed() => _changes.add(null);

  /// A queue as the app has it after a start; a second one is the app started again.
  Future<PhoneDownloads> open() async {
    final queue = PhoneDownloads(
      repository: repository,
      service: service,
      settings: () => settings,
      store: PhoneDownloadStore(databaseFactory: storeFactory),
      freeSpace: () async => free,
      network: () async => network,
      networkChanges: _changes.stream,
      serverUrl: (e) => serverUrl(e),
      refreshEpisode: (e) async => refresh?.call(e),
      onArrived: (e) async => arrived.add(e.episodeId),
      onUnwanted: (guids) async => unwanted.addAll(guids),
      notify: ({required title, required text, progress}) async => notifications.add(title),
      clearNotification: () async => notifications.add('cleared'),
      probe: (_) async => probe,
      retryDelay: (_) => retryDelay,
    );
    await queue.start();
    return queue;
  }

  void dispose() {
    _changes.close();
    if (directory.existsSync()) directory.deleteSync(recursive: true);
  }
}
