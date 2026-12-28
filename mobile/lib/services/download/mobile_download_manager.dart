// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'dart:async';
import 'dart:isolate';
import 'dart:ui';

import 'package:pinepods_mobile/core/environment.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:flutter_downloader/flutter_downloader.dart';
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/services/download/server_file_downloader.dart';
import 'package:pinepods_mobile/services/network/server_connection.dart';

/// A [DownloadManager] for handling downloading of podcasts on a mobile device.
@pragma('vm:entry-point')
class MobileDownloaderManager implements DownloadManager {
  static const portName = 'downloader_send_port';
  final log = Logger('MobileDownloaderManager');
  final ReceivePort _port = ReceivePort();
  final downloadController = StreamController<DownloadProgress>();
  final Map<String, int> _lastUpdateTime = {};
  static ServerFileDownloader? _serverDownloads;
  late final Future<void> _ready;
  final Set<String> _systemTasks = {};

  @override
  Stream<DownloadProgress> get downloadProgress => downloadController.stream;

  MobileDownloaderManager() {
    _serverDownloads = ServerFileDownloader((progress) {
      if (!downloadController.isClosed) downloadController.add(progress);
    });
    _ready = Future.wait([_serverDownloads!.resume(), _init()]).then((_) {}, onError: (Object e) {
      log.warning('Could not pick up earlier downloads: ${e.runtimeType}');
    });
  }

  Future _init() async {
    log.fine('Initialising download manager');

    await FlutterDownloader.initialize();
    IsolateNameServer.removePortNameMapping(portName);

    IsolateNameServer.registerPortWithName(_port.sendPort, portName);

    var tasks = await FlutterDownloader.loadTasks();

    // Update the status of any tasks that may have been updated whilst
    // Pinepods was close or in the background.
    if (tasks != null && tasks.isNotEmpty) {
      for (var t in tasks) {
        if (t.status == DownloadTaskStatus.enqueued || t.status == DownloadTaskStatus.running) {
          _systemTasks.add(t.taskId);
        }
        _updateDownloadState(id: t.taskId, progress: t.progress, status: t.status);

        /// If we are not queued or running we can safely clean up this event
        if (t.status != DownloadTaskStatus.enqueued && t.status != DownloadTaskStatus.running) {
          FlutterDownloader.remove(taskId: t.taskId, shouldDeleteContent: false);
        }
      }
    }

    _port.listen((dynamic data) {
      final id = (data as List<dynamic>)[0] as String;
      final status = DownloadTaskStatus.fromInt(data[1] as int);
      final progress = data[2] as int;

      _updateDownloadState(id: id, progress: progress, status: status);
    });

    FlutterDownloader.registerCallback(downloadCallback, step: 5);
  }

  @override
  Future<Set<String>> runningTasks() async {
    await _ready;
    return {..._systemTasks, ..._serverDownloads!.running};
  }

  @override
  Future<String?> enqueueTask(String url, String downloadPath, String fileName, {bool allowMobileData = true}) async {
    final connection = ServerConnection.instance;
    if (connection.isRouted && connection.isServerAddress(url)) {
      // The system downloader also works in the background, but it can't keep custom
      // headers private or check who is behind a plain http address.
      final route = connection.headers.isEmpty ? await connection.route(Uri.parse(url)) : null;
      if (route == null || !route.url.isScheme('https')) {
        return _serverDownloads!.enqueue(url, downloadPath, fileName);
      }
      url = route.url.toString();
    }

    await _ready;
    return await FlutterDownloader.enqueue(
      url: url,
      savedDir: downloadPath,
      fileName: fileName,
      // The queue shows one notification for everything, and checks the free space.
      showNotification: false,
      openFileFromNotification: false,
      requiresStorageNotLow: false,
      allowCellular: allowMobileData,
      headers: {
        'User-Agent': Environment.userAgent(),
      },
    );
  }

  /// Stop the download with [taskId], whichever downloader has it.
  @override
  Future<void> cancelTask(String taskId, {bool keepPartial = false}) => stopTask(taskId, keepPartial: keepPartial);

  static Future<void> stopTask(String taskId, {bool keepPartial = false}) async {
    if (taskId.startsWith(ServerFileDownloader.idPrefix)) {
      await _serverDownloads?.cancel(taskId, keepPartial: keepPartial);
    } else {
      await FlutterDownloader.cancel(taskId: taskId);
    }
  }

  @override
  void dispose() {
    IsolateNameServer.removePortNameMapping(portName);
    downloadController.close();
  }

  void _updateDownloadState({required String id, required int progress, required DownloadTaskStatus status}) {
    var state = DownloadState.none;
    var updateTime = DateTime.now().millisecondsSinceEpoch;

    if (status == DownloadTaskStatus.enqueued) {
      state = DownloadState.queued;
    } else if (status == DownloadTaskStatus.canceled) {
      state = DownloadState.cancelled;
    } else if (status == DownloadTaskStatus.complete) {
      state = DownloadState.downloaded;
    } else if (status == DownloadTaskStatus.running) {
      state = DownloadState.downloading;
    } else if (status == DownloadTaskStatus.failed) {
      state = DownloadState.failed;
    } else if (status == DownloadTaskStatus.paused) {
      state = DownloadState.paused;
    }

    /// If we are running, we want to limit updates to 1 per second each. Otherwise,
    /// small downloads can cause a flood of events. Any other status we always want
    /// to push through.
    if (status != DownloadTaskStatus.running ||
        progress == 0 ||
        progress == 100 ||
        updateTime > (_lastUpdateTime[id] ?? 0) + 1000) {
      downloadController.add(DownloadProgress(id, progress, state));
      if (status == DownloadTaskStatus.running) {
        _lastUpdateTime[id] = updateTime;
      } else if (status != DownloadTaskStatus.enqueued) {
        _lastUpdateTime.remove(id);
        _systemTasks.remove(id);
      }
    }
  }

  @pragma('vm:entry-point')
  static void downloadCallback(String id, int status, int progress) {
    IsolateNameServer.lookupPortByName('downloader_send_port')?.send([id, status, progress]);
  }
}
