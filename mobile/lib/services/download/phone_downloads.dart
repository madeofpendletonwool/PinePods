import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/core/download_plan.dart';
import 'package:pinepods_mobile/core/utils.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/download/download_device.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/download/server_file_downloader.dart';

/// Why an episode isn't downloading yet.
enum WaitReason { turn, paused, offline, wifi, space, server, host, retry }

/// One podcast's part of the queue.
class PodcastDownloads {
  PodcastDownloads(this.key, this.name, this.artwork);

  final String key;
  final String name;
  final String artwork;
  final List<PhoneDownload> items = [];
  int done = 0;
  int doneBytes = 0;

  int get total => done + items.length;
  Iterable<PhoneDownload> get pending => items.where((i) => i.state != PhoneDownloadState.failed);
  int get failed => items.length - pending.length;
  double get progress => total == 0 ? 0 : (done + pending.fold(0.0, (sum, i) => sum + i.progress)) / total;
}

/// Every episode on its way to the phone, a few at a time.
///
/// All phone downloads go through here, whether tapped, bulk or automatic, so nothing is
/// fetched twice, the phone never fills up, and one page can show what is going on. The
/// queue is stored, and carries on after the app or the phone was restarted.
class PhoneDownloads extends ChangeNotifier {
  PhoneDownloads({
    required this.repository,
    required this.service,
    required this.settings,
    PhoneDownloadStore? store,
    this.freeSpace = _freeSpace,
    this.network = DownloadDevice.network,
    Stream<void>? networkChanges,
    this.serverReachable = _always,
    this.serverUrl = _noServerCopy,
    this.refreshEpisode,
    this.onPhoneChanged,
    this.onArrived,
    this.onUnwanted,
    this.notify = DownloadDevice.notify,
    this.clearNotification = DownloadDevice.clearNotification,
    this.probe = _probe,
    this.retryDelay = _retryDelay,
  }) : store = store ?? PhoneDownloadStore() {
    _networkSub = networkChanges?.listen((_) => unawaited(_pump()));
    _updatesSub = service.updates.listen((p) => _serial(() => _onUpdate(p)));
  }

  /// The app's queue; null until the app has started it.
  static PhoneDownloads? instance;

  /// Few enough to be kind to hosts, battery and mobile connections.
  static const maxActive = 2;

  /// Handed to the system before the app goes to the background, where it may not get to
  /// hand over the next one. The system still runs only a few at once.
  static const maxHandedOver = 10;

  static const _maxAttempts = 3;

  final Repository repository;
  final DownloadService service;
  final PhoneDownloadStore store;
  final AppSettings Function() settings;
  final Future<int?> Function() freeSpace;
  final Future<NetworkKind> Function() network;
  final bool Function() serverReachable;

  /// The address of the server's copy of an episode, when that is what to download.
  final String? Function(PinepodsEpisode episode) serverUrl;

  /// The episode as the server has it now: feeds hand out addresses that expire.
  final Future<PinepodsEpisode?> Function(PinepodsEpisode episode)? refreshEpisode;
  final void Function(String guid, bool onPhone)? onPhoneChanged;
  final Future<void> Function(PinepodsEpisode episode)? onArrived;

  /// Automatic downloads the user cancelled.
  final Future<void> Function(List<String> guids)? onUnwanted;
  final Future<void> Function({required String title, required String text, int? progress}) notify;
  final Future<void> Function() clearNotification;
  final Future<DownloadProblem> Function(String url) probe;
  final Duration Function(int attempt) retryDelay;

  /// Builds the notification's text; set by the app, which knows the language.
  ({String title, String text}) Function(PhoneDownloads queue)? describe;

  final _log = Logger('PhoneDownloads');
  final _progress = ValueNotifier<int>(0);
  StreamSubscription<void>? _networkSub;
  StreamSubscription<DownloadProgress>? _updatesSub;

  final Map<int, PhoneDownload> _items = {};
  List<PhoneDownload>? _sorted;
  PhoneDownloadStatus _status = PhoneDownloadStatus();
  final Map<String, Set<String>> _arrivedInBatch = {};

  /// Podcasts whose host couldn't be reached, and when to try it again.
  final Map<String, ({DateTime until, int tries})> _hostHolds = {};

  NetworkKind _network = NetworkKind.wifi;
  bool _lowSpace = false;
  bool _foreground = true;
  bool _started = false;
  bool _disposed = false;
  Timer? _wake;
  Timer? _tick;
  Future<void> _chain = Future.value();
  bool _pumping = false;
  bool _pumpAgain = false;

  final List<(DateTime, int)> _samples = [];
  int _transferred = 0;
  DateTime _notifiedAt = DateTime(0);
  String? _notified;

  /// Ticks about once a second while something is arriving. The queue itself only
  /// notifies when an episode starts, ends or changes place.
  ValueListenable<int> get progress => _progress;

  // ---------------------------------------------------------------- what's there

  List<PhoneDownload> get items => _sorted ??= _items.values.toList()..sort((a, b) => a.order.compareTo(b.order));

  Iterable<PhoneDownload> get active => items.where((i) => i.state == PhoneDownloadState.active);
  Iterable<PhoneDownload> get waiting => items.where((i) => i.state == PhoneDownloadState.waiting);
  Iterable<PhoneDownload> get failed => items.where((i) => i.state == PhoneDownloadState.failed);

  bool get paused => _status.paused;
  bool get lowSpace => _lowSpace;
  NetworkKind get networkKind => _network;

  int get doneCount => _status.finished.values.fold(0, (sum, t) => sum + t.done);
  int get doneBytes => _status.finished.values.fold(0, (sum, t) => sum + t.bytes);
  int get pendingCount => _items.values.where((i) => i.state != PhoneDownloadState.failed).length;
  int get totalCount => doneCount + pendingCount;
  int get remainingBytes =>
      _items.values.where((i) => i.state != PhoneDownloadState.failed).fold(0, (sum, i) => sum + i.remainingBytes);
  int get receivedBytes => doneBytes + active.fold(0, (sum, i) => sum + i.receivedBytes);
  int get totalBytes => receivedBytes + remainingBytes;
  double get overallProgress => totalBytes == 0 ? 0 : (receivedBytes / totalBytes).clamp(0.0, 1.0);

  bool contains(int episodeId) => _items.containsKey(episodeId);

  /// Episodes waiting or arriving; not the failed ones, which can be added again.
  Set<int> get pendingIds => {
    for (final i in _items.values)
      if (i.state != PhoneDownloadState.failed) i.episodeId,
  };

  List<PodcastDownloads> get groups {
    final groups = <String, PodcastDownloads>{};
    for (final i in items) {
      (groups[i.group] ??= PodcastDownloads(i.group, i.episode.podcastName, i.episode.episodeArtwork)).items.add(i);
    }
    for (final MapEntry(:key, value: tally) in _status.finished.entries) {
      (groups[key] ??= PodcastDownloads(key, tally.name, tally.artwork))
        ..done = tally.done
        ..doneBytes = tally.bytes;
    }
    return groups.values.toList();
  }

  /// Bytes a second over the last while, or null when there's too little to go on.
  double? get speed {
    if (_samples.length < 2 || active.isEmpty) return null;
    final (from, before) = _samples.first;
    final (to, after) = _samples.last;
    final seconds = to.difference(from).inMilliseconds / 1000;
    return seconds < 3 || after <= before ? null : (after - before) / seconds;
  }

  Duration? get timeLeft {
    final speed = this.speed;
    if (speed == null || hold != null || _samples.last.$1.difference(_samples.first.$1).inSeconds < 8) return null;
    return Duration(seconds: (remainingBytes / speed).round());
  }

  /// Whether there is something to tell the user about. Automatic downloads waiting for
  /// Wi-Fi are nobody's worry.
  bool get isBusy => pendingCount > 0 && !paused && (hold == null || _pending.any((i) => !i.automatic));

  Iterable<PhoneDownload> get _pending => _items.values.where((i) => i.state != PhoneDownloadState.failed);

  /// What keeps everything from moving, if anything does.
  WaitReason? get hold {
    if (pendingCount == 0) return null;
    if (paused) return WaitReason.paused;
    if (_network == NetworkKind.none) return WaitReason.offline;
    if (_lowSpace && active.isEmpty) return WaitReason.space;
    if (active.any((i) => i.started || _mayUseNetwork(i))) return null;
    final reasons = {for (final i in _pending) waitReason(i)};
    return reasons.length == 1 && reasons.single != WaitReason.turn ? reasons.single : null;
  }

  WaitReason waitReason(PhoneDownload item) {
    if (paused) return WaitReason.paused;
    if (_network == NetworkKind.none) return WaitReason.offline;
    if (!_mayUseNetwork(item)) return WaitReason.wifi;
    if (_hostHeld(item)) return item.fromServer ? WaitReason.server : WaitReason.host;
    if (_lowSpace) return WaitReason.space;
    if (_isLater(item.retryAt)) return WaitReason.retry;
    return WaitReason.turn;
  }

  /// When a held item's host is tried again.
  DateTime? retryTime(PhoneDownload item) => _hostHolds[item.group]?.until ?? item.retryAt;

  bool _isLater(DateTime? time) => time != null && time.isAfter(DateTime.now());
  bool _hostHeld(PhoneDownload item) => _isLater(_hostHolds[item.group]?.until);

  /// Whether the system can hold on to [item] until there's Wi-Fi: in the background the app
  /// may be asleep by then. Copies from the server can need the app's own downloader.
  bool _leftToSystem(PhoneDownload item) =>
      !_foreground && _network != NetworkKind.none && (item.skipServerCopy || serverUrl(item.episode) == null);

  bool _mayUseNetwork(PhoneDownload item) =>
      _network == NetworkKind.wifi || (_network != NetworkKind.none && item.allowMobileData);

  Future<double?> learnedRate(PinepodsEpisode episode) => store.rate(PhoneDownload.groupOf(episode));

  // -------------------------------------------------------------------- the queue

  /// Picks up where the app left off.
  Future<void> start() => _serial(() async {
    if (_started) return;
    _status = await store.loadStatus();
    for (final item in await store.load()) {
      _items.putIfAbsent(item.episodeId, () => item);
    }
    _sorted = null;
    await _checkAccount();
    await _reconcile();
    _started = true;
    _changed();
    unawaited(_pump());
  });

  /// Matches what we thought was arriving with what the downloaders say.
  Future<void> _reconcile() async {
    final items = _items.values.where((i) => i.state == PhoneDownloadState.active).toList();
    if (items.isEmpty) return;
    final running = await service.runningTasks();
    for (final item in items) {
      if (running.contains(item.taskId)) {
        final row = await repository.findEpisodeByGuid(item.guid);
        if (row?.filename != null) item.path = await _pathOf(row!);
        item.started = true;
        continue;
      }
      final row = await repository.findEpisodeByGuid(item.guid);
      if (row != null && row.downloadState == DownloadState.downloaded) {
        await _arrived(item);
      } else {
        item
          ..state = PhoneDownloadState.waiting
          ..taskId = null;
        await store.save([item]);
      }
    }
  }

  /// Drops the queue of an account that is no longer signed in here.
  Future<void> _checkAccount() async {
    final s = settings();
    if (s.pinepodsServer == null || s.pinepodsUserId == null) return;
    final account = '${s.pinepodsServer}|${s.pinepodsUserId}';
    if (_status.account == account) return;
    final other = _status.account != null;
    _status.account = account;
    if (other && _items.isNotEmpty) await _drop(_items.values.toList());
    if (other) _status.finished.clear();
    await store.saveStatus(_status);
  }

  Future<void> accountChanged() => _serial(() async {
    if (!_started) return;
    await _checkAccount();
    _changed();
  });

  /// Queues [episodes] and returns the batch's id, or null when they were all there
  /// already. Episodes on the phone are the caller's to leave out.
  ///
  /// [first] puts them ahead of everything waiting, for something the user wants now.
  Future<String?> add(
    List<PinepodsEpisode> episodes, {
    required bool allowMobileData,
    bool automatic = false,
    bool first = false,
    double? rate,
  }) async {
    String? batch;
    await _serial(() async {
      await _checkAccount();
      // Start counting afresh once the last lot is done.
      if (pendingCount == 0) {
        _status.finished.clear();
        _arrivedInBatch.clear();
        _samples.clear();
      }
      final id = DateTime.now().microsecondsSinceEpoch.toString();
      final orders = _items.values.map((i) => i.order);
      var order = orders.isEmpty
          ? 0.0
          : (first ? orders.reduce(math.min) - episodes.length : orders.reduce(math.max) + 1);
      final added = <PhoneDownload>[];
      final changed = <PhoneDownload>[];
      for (final episode in episodes) {
        if (episode.episodeId <= 0) continue;
        final existing = _items[episode.episodeId];
        if (existing != null && existing.state != PhoneDownloadState.failed) {
          // Asked for by hand after all: bring it forward, and let it use what was allowed.
          if (!automatic && (first || (allowMobileData && !existing.allowMobileData))) {
            existing.allowMobileData |= allowMobileData;
            if (first && existing.state == PhoneDownloadState.waiting) existing.order = order++;
            changed.add(existing);
          }
          continue;
        }
        added.add(
          PhoneDownload(
            episode: episode,
            order: order++,
            batch: id,
            allowMobileData: allowMobileData,
            automatic: automatic,
            expectedBytes: estimateBytes(episode, rate: rate ?? await store.rate(PhoneDownload.groupOf(episode))),
          ),
        );
      }
      for (final item in added) {
        _items[item.episodeId] = item;
      }
      if (added.isNotEmpty || changed.isNotEmpty) {
        await store.save([...added, ...changed]);
        _sorted = null;
      }
      if (added.isEmpty) return;
      await store.saveStatus(_status);
      batch = id;
      for (final item in added) {
        onPhoneChanged?.call(item.guid, true);
      }
    });
    _changed();
    unawaited(_pump());
    return batch;
  }

  /// Takes back a batch that was just started, including what has already arrived.
  Future<void> undo(String batch) => _serial(() async {
    await _drop(_items.values.where((i) => i.batch == batch).toList());
    for (final guid in _arrivedInBatch.remove(batch) ?? const <String>{}) {
      await _deleteFile(guid);
      onPhoneChanged?.call(guid, false);
    }
    if (_items.isEmpty) _status.finished.clear();
    await store.saveStatus(_status);
    _changed();
    unawaited(_pump());
  });

  /// [byUser] is false when the app itself no longer needs an automatic download.
  Future<void> cancel(int episodeId, {bool byUser = true}) =>
      _cancelWhere((i) => i.episodeId == episodeId, byUser: byUser);

  /// Cancels what's left of one podcast's downloads. Episodes already here stay.
  Future<void> cancelGroup(String group) => _cancelWhere((i) => i.group == group);

  Future<void> cancelAll() => _cancelWhere((_) => true);

  Future<void> _cancelWhere(bool Function(PhoneDownload) test, {bool byUser = true}) => _serial(() async {
    final items = _items.values.where(test).toList();
    await _drop(items);
    final unwanted = [
      for (final i in items)
        if (byUser && i.automatic) i.guid,
    ];
    if (unwanted.isNotEmpty) await onUnwanted?.call(unwanted);
    _changed();
    unawaited(_pump());
  });

  /// Removes [items] and anything that has arrived of them.
  Future<void> _drop(List<PhoneDownload> items) async {
    if (items.isEmpty) return;
    for (final item in items) {
      _items.remove(item.episodeId);
    }
    _sorted = null;
    await store.remove(items.map((i) => i.episodeId));
    for (final item in items) {
      await _stop(item);
      onPhoneChanged?.call(item.guid, false);
    }
    // Nothing left to resume, and the next download shouldn't wait for it.
    if (_status.paused && pendingCount == 0) {
      _status.paused = false;
      await store.saveStatus(_status);
    }
  }

  Future<void> setPaused(bool value) => _serial(() async {
    if (_status.paused == value) return;
    _status.paused = value;
    await store.saveStatus(_status);
    if (value) {
      await _sendBack(active.toList());
    } else {
      _retryNow();
    }
    _changed();
    unawaited(_pump());
  });

  /// Tries failed and held episodes again right away.
  Future<void> retry({int? episodeId, String? group}) => _serial(() async {
    final items = _items.values
        .where(
          (i) =>
              i.state == PhoneDownloadState.failed &&
              (episodeId == null || i.episodeId == episodeId) &&
              (group == null || i.group == group),
        )
        .toList();
    if (pendingCount == 0 && items.isNotEmpty) _samples.clear();
    for (final item in items) {
      item
        ..state = PhoneDownloadState.waiting
        ..problem = null
        ..attempts = 0
        ..refreshed = false
        ..skipServerCopy = false
        ..retryAt = null;
      onPhoneChanged?.call(item.guid, true);
    }
    await store.save(items);
    _retryNow();
    _changed();
    unawaited(_pump());
  });

  /// Lets what's waiting for Wi-Fi use mobile data after all. The user has agreed to it.
  Future<void> useMobileData() => _serial(() async {
    final items = _items.values.where((i) => !i.allowMobileData && i.state != PhoneDownloadState.failed).toList();
    for (final item in items) {
      item.allowMobileData = true;
    }
    await store.save(items);
    _changed();
    unawaited(_pump());
  });

  /// Forgets what has arrived and what failed, for a page that starts empty again.
  Future<void> clearFinished() => _serial(() async {
    await _drop(failed.toList());
    _status.finished.clear();
    await store.saveStatus(_status);
    _changed();
  });

  void _retryNow() {
    _hostHolds.clear();
    for (final item in _items.values) {
      item.retryAt = null;
    }
  }

  /// The app came to the front or went to the background.
  void setForeground(bool value) {
    if (_foreground == value) return;
    _foreground = value;
    _samples.clear();
    if (value) _measure();
    unawaited(_pump());
  }

  // --------------------------------------------------------------------- running it

  /// Runs [body] after whatever is changing the queue already.
  Future<void> _serial(Future<void> Function() body) {
    final next = _chain.then((_) => _disposed ? null : body());
    _chain = next.catchError((Object e, StackTrace stack) {
      _log.warning('Download queue: ${e.runtimeType}', e, stack);
    });
    return _chain;
  }

  Future<void> _pump() async {
    if (_pumping) {
      _pumpAgain = true;
      return;
    }
    _pumping = true;
    try {
      do {
        _pumpAgain = false;
        await _serial(_fill);
      } while (_pumpAgain && !_disposed);
    } finally {
      _pumping = false;
    }
  }

  Future<void> _fill() async {
    if (!_started) return;
    _wake?.cancel();
    final before = (_network, _lowSpace);
    _network = await network();

    if (!paused) {
      // Moved off Wi-Fi: whatever isn't allowed to follow waits.
      await _sendBack(
        active
            .where((i) => _network != NetworkKind.none && !_mayUseNetwork(i) && (i.started || !_leftToSystem(i)))
            .toList(),
      );
      await _startMore();
    }
    if (before != (_network, _lowSpace)) _changed();
    _updateTick();
    _updateNotification();
  }

  Future<void> _startMore() async {
    if (_network == NetworkKind.none) return;
    final limit = _foreground ? maxActive : maxHandedOver;
    int? free;
    var asked = false;
    for (final item in waiting.toList()) {
      if (active.length >= limit) return;
      if (!(_mayUseNetwork(item) || _leftToSystem(item)) || _hostHeld(item) || _isLater(item.retryAt)) continue;
      if (_beginning.contains(item.episodeId)) continue;
      if (!asked) {
        free = await freeSpace();
        asked = true;
      }
      if (free != null) {
        final promised = active.fold(0, (sum, i) => sum + i.remainingBytes);
        if (free - promised - item.expectedBytes < spareBytes) {
          _lowSpace = true;
          _wakeIn(const Duration(minutes: 1));
          return;
        }
      }
      _lowSpace = false;
      item
        ..state = PhoneDownloadState.active
        ..started = false
        ..receivedBytes = 0;
      _changed();
      // Not awaited: a slow host only takes up its own place.
      unawaited(_begin(item));
    }
    if (!waiting.any((i) => waitReason(i) == WaitReason.space)) _lowSpace = false;

    final times = [
      for (final i in waiting)
        if (_mayUseNetwork(i)) ...[_hostHolds[i.group]?.until, i.retryAt],
    ].whereType<DateTime>().where(_isLater).toList();
    if (times.isNotEmpty) {
      _wakeIn(
        times.reduce((a, b) => a.isBefore(b) ? a : b).difference(DateTime.now()) + const Duration(milliseconds: 100),
      );
    }
  }

  void _wakeIn(Duration delay) {
    _wake?.cancel();
    _wake = Timer(delay, () => unawaited(_pump()));
  }

  /// Episodes being handed to a downloader. One that was cancelled and added again has to
  /// wait for the first try to be out of the way.
  final Set<int> _beginning = {};

  Future<void> _begin(PhoneDownload item) async {
    _beginning.add(item.episodeId);
    StartedDownload? started;
    DownloadProblem? problem;
    try {
      final row = _rowFor(item);
      final serverCopy = item.skipServerCopy ? null : serverUrl(item.episode);
      item.fromServer = serverCopy != null;
      row.downloadUrl = serverCopy;
      // An earlier attempt's row is taken over rather than doubled.
      final earlier = await repository.findEpisodesByGuidOrLegacy(item.guid);
      row.id = earlier.where((e) => e.guid == item.guid).firstOrNull?.id;
      started = await service.start(row, allowMobileData: item.allowMobileData, resume: item.interruptions > 1);
    } on DownloadStartException catch (e) {
      problem = e.problem;
    } catch (e) {
      _log.warning('Could not start a download: ${e.runtimeType}');
      problem = DownloadProblem.unknown;
    }

    var failed = false;
    await _serial(() async {
      _beginning.remove(item.episodeId);
      final task = started;
      if (!identical(_items[item.episodeId], item) || item.state != PhoneDownloadState.active) {
        // Cancelled or paused meanwhile.
        if (task != null) {
          await service.cancel(task.taskId);
          await _deleteFile(item.guid);
        }
        unawaited(_pump());
        return;
      }
      if (task == null) {
        failed = true;
        return;
      }
      item
        ..taskId = task.taskId
        ..path = task.path;
      await store.save([item]);
      final early = _unclaimed.remove(task.taskId);
      if (early != null) await _onUpdate(early);
    });
    if (failed) await _handleFailure(item, problem: problem);
  }

  /// Ends that came in before the queue knew the task's id.
  final Map<String, DownloadProgress> _unclaimed = {};

  Episode _rowFor(PhoneDownload item) {
    final e = item.episode;
    return Episode(
      guid: item.guid,
      pguid: 'pinepods_${e.podcastName.replaceAll(' ', '_').toLowerCase()}',
      podcast: e.podcastName,
      title: e.episodeTitle,
      description: e.episodeDescription,
      imageUrl: e.episodeArtwork,
      // Stays the feed's address, which names the file and matches what's playing.
      contentUrl: e.episodeUrl,
      duration: e.episodeDuration,
      publicationDate: DateTime.tryParse(e.episodePubDate),
      author: e.podcastName,
      // Episode.position is stored in milliseconds; listenDuration is seconds.
      position: (e.listenDuration ?? 0) * 1000,
      played: e.completed,
      isVideo: e.isVideo,
      chapters: [],
      transcriptUrls: [],
    );
  }

  Future<void> _onUpdate(DownloadProgress p) async {
    final item = _items.values.where((i) => i.taskId == p.id).firstOrNull;
    if (item == null) {
      if (p.status != DownloadState.downloading && p.status != DownloadState.queued) {
        _unclaimed[p.id] = p;
        if (_unclaimed.length > 20) _unclaimed.remove(_unclaimed.keys.first);
      }
      return;
    }
    switch (p.status) {
      case DownloadState.queued:
        break;
      case DownloadState.downloading:
        final first = !item.started;
        item.started = true;
        await _record(item, p);
        if (first) _changed();
      case DownloadState.downloaded:
        await _arrived(item);
      case DownloadState.failed:
        unawaited(_handleFailure(item, httpStatus: p.httpStatus));
      case DownloadState.cancelled:
      case DownloadState.paused:
      case DownloadState.none:
        // Not us: the system took it away, for the network, the battery or its time limit.
        item.interruptions++;
        final resume = item.interruptions > 1;
        await _release(item, keepFile: resume);
        item.retryAt = DateTime.now().add(retryDelay(item.interruptions));
        await store.save([item]);
        _changed();
        unawaited(_pump());
    }
  }

  Future<void> _record(PhoneDownload item, DownloadProgress p) async {
    var received = p.receivedBytes;
    if (p.totalBytes != null) item.expectedBytes = p.totalBytes!;
    if (received == null) {
      // The system downloader only gives a percentage, but on Android its file is there to measure.
      final length = await _lengthOf(item.path);
      if (length > 0 && p.percentage >= 5) {
        item.expectedBytes = length * 100 ~/ p.percentage;
        received = length;
      } else {
        received = item.expectedBytes * p.percentage.clamp(0, 99) ~/ 100;
      }
    }
    _received(item, received);
  }

  void _received(PhoneDownload item, int bytes) {
    if (bytes > item.expectedBytes) item.expectedBytes = bytes;
    if (bytes <= item.receivedBytes) return;
    _transferred += bytes - item.receivedBytes;
    item.receivedBytes = bytes;
  }

  Future<void> _arrived(PhoneDownload item) async {
    final row = await repository.findEpisodeByGuid(item.guid);
    final path = row?.filename == null ? null : await _pathOf(row!);
    final size = await _lengthOf(path);
    if (row == null || size == 0 || await _isWebPage(path!)) {
      unawaited(_handleFailure(item, problem: size == 0 ? DownloadProblem.unknown : DownloadProblem.notAudio));
      return;
    }
    if (_started) _received(item, size);
    _hostHolds.remove(item.group);
    _items.remove(item.episodeId);
    _sorted = null;
    final tally = _status.finished[item.group] ??= PodcastTally(item.episode.podcastName, item.episode.episodeArtwork);
    tally
      ..done += 1
      ..bytes += size;
    (_arrivedInBatch[item.batch] ??= {}).add(item.guid);
    await store.remove([item.episodeId]);
    await store.saveStatus(_status);
    if (item.episode.episodeDuration > 60) await store.learnRate(item.group, size / item.episode.episodeDuration);
    onPhoneChanged?.call(item.guid, true);
    await onArrived?.call(item.episode);
    _changed();
    if (pendingCount == 0) await _finished();
    unawaited(_pump());
  }

  /// Finds out what went wrong, away from the queue so a slow host doesn't hold it up.
  Future<void> _handleFailure(PhoneDownload item, {DownloadProblem? problem, int? httpStatus}) async {
    final taskId = item.taskId;
    final found = problem ?? await _diagnose(item, httpStatus);
    PinepodsEpisode? fresh;
    if (_mayRefresh(item, found)) {
      fresh = await refreshEpisode!(
        item.episode,
      ).timeout(const Duration(seconds: 20), onTimeout: () => null).catchError((Object _) => null);
    }
    await _serial(() async {
      final current =
          identical(_items[item.episodeId], item) && item.state == PhoneDownloadState.active && item.taskId == taskId;
      if (current) await _failed(item, found, fresh);
    });
  }

  bool _hasFeedInstead(PhoneDownload item) => item.fromServer && !item.episode.isYoutube && !item.skipServerCopy;

  bool _mayRefresh(PhoneDownload item, DownloadProblem problem) =>
      refreshEpisode != null &&
      !item.refreshed &&
      !_hasFeedInstead(item) &&
      problem != DownloadProblem.unreachable &&
      problem != DownloadProblem.unsupported;

  Future<void> _failed(PhoneDownload item, DownloadProblem problem, PinepodsEpisode? fresh) async {
    _log.info('Download failed: ${problem.name}');
    final mayRefresh = _mayRefresh(item, problem);
    await _release(item);

    if (problem == DownloadProblem.unreachable) {
      // The host, not the episode. Leave the podcast alone for a bit rather than working
      // through all of it one failure at a time.
      _network = await network();
      if (_network != NetworkKind.none) {
        final tries = (_hostHolds[item.group]?.tries ?? 0) + 1;
        _hostHolds[item.group] = (until: DateTime.now().add(retryDelay(tries + 2)), tries: tries);
      }
    } else if (_hasFeedInstead(item)) {
      // The server's copy is gone or broken; the feed still has the episode.
      item.skipServerCopy = true;
    } else if (mayRefresh) {
      // Addresses expire. The server has the feed's latest.
      item.refreshed = true;
      if (fresh != null && fresh.episodeUrl.isNotEmpty) item.episode = _withAddress(item.episode, fresh);
      item.retryAt = DateTime.now().add(retryDelay(1));
    } else if ((problem == DownloadProblem.hostError || problem == DownloadProblem.unknown) &&
        ++item.attempts < _maxAttempts) {
      item.retryAt = DateTime.now().add(retryDelay(item.attempts + 1));
    } else {
      item
        ..state = PhoneDownloadState.failed
        ..problem = problem;
      onPhoneChanged?.call(item.guid, false);
    }
    await store.save([item]);
    _changed();
    if (pendingCount == 0) await _finished();
    unawaited(_pump());
  }

  static PinepodsEpisode _withAddress(PinepodsEpisode e, PinepodsEpisode fresh) =>
      PinepodsEpisode.fromJson({...e.toJson(), 'episodeurl': fresh.episodeUrl, 'downloaded': fresh.downloaded});

  Future<DownloadProblem> _diagnose(PhoneDownload item, int? httpStatus) async {
    if (httpStatus != null) return problemForStatus(httpStatus);
    if (await network() == NetworkKind.none) return DownloadProblem.unreachable;
    if (item.fromServer) return serverReachable() ? DownloadProblem.hostError : DownloadProblem.unreachable;
    return probe(item.episode.episodeUrl);
  }

  /// Puts running downloads back in the queue.
  Future<void> _sendBack(List<PhoneDownload> items) async {
    if (items.isEmpty) return;
    for (final item in items) {
      await _release(item, keepPartial: true);
    }
    await store.save(items);
    _changed();
  }

  Future<void> _release(PhoneDownload item, {bool keepPartial = false, bool keepFile = false}) async {
    item.state = PhoneDownloadState.waiting;
    await _stop(item, keepPartial: keepPartial, keepFile: keepFile);
    item
      ..started = false
      ..receivedBytes = 0;
  }

  /// Stops [item]'s transfer and clears up after it.
  Future<void> _stop(PhoneDownload item, {bool keepPartial = false, bool keepFile = false}) async {
    final taskId = item.taskId;
    final path = item.path;
    item.taskId = null;
    final row = await repository.findEpisodeByGuid(item.guid);
    if (row != null && row.downloadState != DownloadState.downloaded) await repository.deleteEpisode(row);
    if (taskId != null) {
      await service.cancel(taskId, keepPartial: keepPartial);
      _unclaimed.remove(taskId);
      if (path != null) {
        if (!keepFile) await _delete(path);
        item.partial = keepPartial && taskId.startsWith(ServerFileDownloader.idPrefix)
            ? ServerFileDownloader.partialOf(path)
            : null;
      }
    } else if (!keepPartial && item.partial != null) {
      await _delete(item.partial!);
      item.partial = null;
    }
  }

  Future<void> _deleteFile(String guid) async {
    for (final row in await repository.findEpisodesByGuidOrLegacy(guid)) {
      if (row.filename != null) await _delete(await _pathOf(row));
      await repository.deleteEpisode(row);
    }
  }

  static Future<String> _pathOf(Episode row) => resolvePath(row);

  static Future<void> _delete(String path) async {
    try {
      await File(path).delete();
    } on FileSystemException {
      // Never written, or already gone.
    }
  }

  static Future<int> _lengthOf(String? path) async {
    if (path == null) return 0;
    try {
      return await File(path).length();
    } on FileSystemException {
      return 0;
    }
  }

  /// A sign-in or "link expired" page, sent as if it were the episode.
  static Future<bool> _isWebPage(String path) async {
    final file = await File(path).open();
    try {
      final start = String.fromCharCodes(await file.read(64)).trimLeft().toLowerCase();
      return start.startsWith('<!doctype') || start.startsWith('<html');
    } finally {
      await file.close();
    }
  }

  // ------------------------------------------------------------- telling the user

  void _changed() {
    if (_disposed) return;
    _sorted = null;
    notifyListeners();
    _updateNotification();
  }

  void _updateTick() {
    final running = active.any((i) => i.started || _mayUseNetwork(i));
    if (running == (_tick != null)) return;
    _tick?.cancel();
    _tick = running ? Timer.periodic(const Duration(seconds: 1), (_) => unawaited(_measure())) : null;
    if (!running) _samples.clear();
  }

  int _ticks = 0;

  Future<void> _measure() async {
    if (_disposed) return;
    _ticks++;
    // Nobody is looking: the odd figure for the notification will do.
    if (!_foreground && _ticks % 5 != 0) return;
    for (final item in active.toList()) {
      if (!item.started || item.path == null) continue;
      final length = await _lengthOf(item.path);
      if (length > 0) _received(item, length);
    }
    _samples.add((DateTime.now(), _transferred));
    while (_samples.length > 20) {
      _samples.removeAt(0);
    }
    if (_ticks % 15 == 0 && active.isNotEmpty) await _checkSpace();
    _progress.value++;
    _updateNotification();
  }

  /// Other apps use the space too. Stop before the phone is full.
  Future<void> _checkSpace() async {
    final free = await freeSpace();
    if (free == null || free > spareBytes ~/ 2) return;
    await _serial(() async {
      _lowSpace = true;
      await _sendBack(active.toList());
      _wakeIn(const Duration(minutes: 1));
    });
  }

  Future<void> _finished() async {
    _notified = null;
    final text = describe?.call(this);
    // One episode finishing in front of you needs no notification.
    if (text == null || (doneCount == 0 && failed.isEmpty) || (_foreground && doneCount + failed.length < 2)) {
      await clearNotification();
    } else {
      await notify(title: text.title, text: text.text);
    }
  }

  void _updateNotification() {
    final describe = this.describe;
    if (describe == null || _disposed || !_started) return;
    if (pendingCount == 0) {
      if (_notified != null) {
        _notified = null;
        unawaited(clearNotification());
      }
      return;
    }
    final hold = this.hold;
    if (!isBusy) {
      if (_notified != null) unawaited(clearNotification());
      _notified = null;
      return;
    }
    final now = DateTime.now();
    if (hold == null && _notified != null && now.difference(_notifiedAt) < const Duration(seconds: 3)) return;
    final text = describe(this);
    final progress = (overallProgress * 1000).round();
    final signature = '${text.title}|${text.text}|${hold == null ? progress : ''}';
    if (signature == _notified) return;
    _notified = signature;
    _notifiedAt = now;
    unawaited(notify(title: text.title, text: text.text, progress: hold == null ? progress : null));
  }

  @override
  void dispose() {
    _disposed = true;
    _wake?.cancel();
    _tick?.cancel();
    _networkSub?.cancel();
    _updatesSub?.cancel();
    _progress.dispose();
    super.dispose();
  }

  // -------------------------------------------------------------------- defaults

  static bool _always() => true;
  static String? _noServerCopy(PinepodsEpisode _) => null;

  static Future<int?> _freeSpace() async => (await DownloadDevice.space(await getStorageDirectory()))?.free;

  /// 5 s, 40 s, 2 min ... up to half an hour.
  static Duration _retryDelay(int attempt) => Duration(seconds: math.min(5 * attempt * attempt * attempt, 1800));

  static DownloadProblem problemForStatus(int status) => switch (status) {
    404 || 410 => DownloadProblem.gone,
    401 || 402 || 403 || 451 => DownloadProblem.refused,
    200 => DownloadProblem.notAudio,
    >= 400 => DownloadProblem.hostError,
    _ => DownloadProblem.unknown,
  };

  static Future<DownloadProblem> _probe(String url) async {
    try {
      final found = await resolveDownload(url);
      return found.status < 400 ? DownloadProblem.unknown : problemForStatus(found.status);
    } catch (_) {
      return DownloadProblem.unreachable;
    }
  }
}
