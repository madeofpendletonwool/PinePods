// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'dart:async';

import 'package:pinepods_mobile/entities/downloadable.dart';

class DownloadProgress {
  final String id;
  final int percentage;
  final DownloadState status;

  /// Exact figures, from the downloader that has them.
  final int? receivedBytes;
  final int? totalBytes;

  /// What the server answered when it refused.
  final int? httpStatus;

  DownloadProgress(
    this.id,
    this.percentage,
    this.status, {
    this.receivedBytes,
    this.totalBytes,
    this.httpStatus,
  });
}

abstract class DownloadManager {
  Future<String?> enqueueTask(String url, String downloadPath, String fileName, {bool allowMobileData = true});

  /// Stops a download. [keepPartial] leaves what has arrived for a later try, where the
  /// downloader can carry on from it.
  Future<void> cancelTask(String taskId, {bool keepPartial = false});

  /// The downloads still under way, including any from before the app was closed.
  Future<Set<String>> runningTasks();

  Stream<DownloadProgress> get downloadProgress;

  void dispose();
}
