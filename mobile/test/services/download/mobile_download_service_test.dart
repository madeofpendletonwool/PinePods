import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:path/path.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/repository/sembast/sembast_repository.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/mobile_download_service.dart';
import 'package:pinepods_mobile/services/podcast/podcast_service.dart';
import 'package:rxdart/rxdart.dart';
import 'package:sembast/sembast_memory.dart';
import 'package:shared_preferences/shared_preferences.dart';

class _Podcasts extends Mock implements PodcastService {}

class _Manager implements DownloadManager {
  final events = StreamController<DownloadProgress>();
  int _next = 0;

  @override
  Stream<DownloadProgress> get downloadProgress => events.stream;

  @override
  Future<String?> enqueueTask(String url, String path, String name, {bool allowMobileData = true}) async {
    File(join(path, name)).writeAsStringSync('ID3 audio');
    return 'task-${_next++}';
  }

  @override
  Future<void> cancelTask(String taskId, {bool keepPartial = false}) async {}

  @override
  Future<Set<String>> runningTasks() async => {};

  @override
  void dispose() => events.close();
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const paths = MethodChannel('plugins.flutter.io/path_provider');
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  late Directory directory;
  late HttpServer host;
  late SembastRepository repository;
  late _Manager manager;
  late MobileDownloadService service;
  late List<String> asked;
  late Completer<void> artwork;

  setUp(() async {
    HttpOverrides.global = null;
    SharedPreferences.setMockInitialValues({});
    directory = Directory.systemTemp.createTempSync('download_service');
    messenger.setMockMethodCallHandler(paths, (_) async => directory.path);
    asked = [];
    artwork = Completer<void>();
    host = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    host.listen((request) async {
      asked.add(request.uri.path);
      await artwork.future;
      request.response.add([1, 2, 3]);
      await request.response.close();
    });
    repository = SembastRepository(
      cleanup: false,
      databaseName: 'test.db',
      databaseFactory: newDatabaseFactoryMemory(),
    );
    MobileDownloadService.downloadProgress = BehaviorSubject<DownloadProgress>();
    manager = _Manager();
    service = MobileDownloadService(repository: repository, downloadManager: manager, podcastService: _Podcasts());
  });

  tearDown(() async {
    messenger.setMockMethodCallHandler(paths, null);
    if (!artwork.isCompleted) artwork.complete();
    await host.close(force: true);
    service.dispose();
    directory.deleteSync(recursive: true);
  });

  Episode episode(int id) => Episode(
    guid: 'pinepods_$id',
    podcast: 'Some Podcast',
    title: 'Episode $id',
    contentUrl: 'https://example.com/$id.mp3',
    imageUrl: 'http://127.0.0.1:${host.port}/cover.png',
    duration: 60,
    chapters: [],
    transcriptUrls: [],
  )..downloadUrl = 'http://127.0.0.1/$id.mp3';

  test('finished episodes are done before their shared artwork, which is fetched once', () async {
    final done = service.updates.where((u) => u.status == DownloadState.downloaded).take(2).toList();
    final first = await service.start(episode(1));
    final second = await service.start(episode(2));
    manager.events
      ..add(DownloadProgress(first.taskId, 100, DownloadState.downloaded))
      ..add(DownloadProgress(second.taskId, 100, DownloadState.downloaded));

    await done.timeout(const Duration(seconds: 5));
    expect((await repository.findEpisodeByGuid('pinepods_2'))!.downloadState, DownloadState.downloaded);

    artwork.complete();
    for (var i = 0; i < 100; i++) {
      final row = await repository.findEpisodeByGuid('pinepods_2');
      if (row!.localImagePath != null) break;
      await Future<void>.delayed(const Duration(milliseconds: 20));
    }
    for (final id in [1, 2]) {
      final row = (await repository.findEpisodeByGuid('pinepods_$id'))!;
      expect(File(row.localImagePath!).existsSync(), isTrue);
    }
    expect(asked, ['/cover.png']);
  });

  test('an end that comes in before the episode is stored still counts', () async {
    final done = service.updates.firstWhere((u) => u.status == DownloadState.downloaded);
    manager.events.add(DownloadProgress('task-0', 100, DownloadState.downloaded));
    await Future<void>.delayed(const Duration(milliseconds: 20));
    await service.start(episode(3));

    await done.timeout(const Duration(seconds: 5));
    expect((await repository.findEpisodeByGuid('pinepods_3'))!.downloadState, DownloadState.downloaded);
  });
}
