// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';

typedef StartedDownload = ({String taskId, String path});

/// A download that can't begin, and why.
class DownloadStartException implements Exception {
  const DownloadStartException(this.problem);
  final DownloadProblem problem;
}

abstract class DownloadService {
  Future<bool> downloadEpisode(Episode episode);

  /// Hands [episode] to a downloader and records it. With [resume], a half-finished file
  /// is carried on from where the host allows it. Throws [DownloadStartException].
  Future<StartedDownload> start(Episode episode, {bool allowMobileData = true, bool resume = false});

  /// Every change to a download, once the episode it belongs to has been stored.
  Stream<DownloadProgress> get updates;

  Future<void> cancel(String taskId, {bool keepPartial = false});

  Future<Set<String>> runningTasks();

  Future<Episode?> findEpisodeByTaskId(String taskId);

  void dispose();
}
