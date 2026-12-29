// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:pinepods_mobile/core/media_type.dart';
import 'package:pinepods_mobile/core/utils.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/transcript.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/podcast/podcast_service.dart';
import 'package:collection/collection.dart' show IterableExtension;
import 'package:crypto/crypto.dart' show sha1;
import 'package:http/http.dart' as http;
import 'package:logging/logging.dart';
import 'package:mp3_info/mp3_info.dart';
import 'package:path/path.dart' show join;
import 'package:rxdart/rxdart.dart';
import 'package:pinepods_mobile/ui/utils/thumbnail.dart';

/// An implementation of a [DownloadService] that handles downloading
/// of episodes on mobile.
class MobileDownloadService extends DownloadService {
  static BehaviorSubject<DownloadProgress> downloadProgress = BehaviorSubject<DownloadProgress>();

  final log = Logger('MobileDownloadService');
  final Repository repository;
  final DownloadManager downloadManager;
  final PodcastService podcastService;

  final _updates = StreamController<DownloadProgress>.broadcast();

  /// Handles events one at a time, so two for one episode can't overwrite each other.
  Future<void> _handled = Future.value();

  /// Ends that arrived before their episode was stored: a tiny file can finish that fast.
  final Map<String, DownloadProgress> _early = {};

  /// Tasks whose episode has already been stored as downloading.
  final Set<String> _underWay = {};

  /// Artwork being fetched, as many episodes share one image.
  final Map<String, Future<bool>> _artwork = {};
  final Map<String, DateTime> _artworkFailed = {};

  MobileDownloadService({required this.repository, required this.downloadManager, required this.podcastService}) {
    downloadManager.downloadProgress.pipe(downloadProgress);
    downloadProgress.listen((progress) {
      _handled = _handled.then((_) => _updateDownloadProgress(progress)).catchError((Object e, StackTrace stack) {
        log.warning('Could not record a download', e, stack);
      });
    });
  }

  @override
  Stream<DownloadProgress> get updates => _updates.stream;

  @override
  Future<void> cancel(String taskId, {bool keepPartial = false}) {
    _underWay.remove(taskId);
    return downloadManager.cancelTask(taskId, keepPartial: keepPartial);
  }

  @override
  Future<Set<String>> runningTasks() async {
    final running = await downloadManager.runningTasks();
    await _handled;
    return running;
  }

  @override
  void dispose() {
    _updates.close();
    downloadManager.dispose();
  }

  @override
  Future<bool> downloadEpisode(Episode episode) async {
    try {
      await start(episode);
      return true;
    } catch (e) {
      log.warning('Episode download failed (${episode.title}): ${e.runtimeType}');
      return false;
    }
  }

  @override
  Future<StartedDownload> start(Episode episode, {bool allowMobileData = true, bool resume = false}) async {
    await _fetchExtras(episode);

    final episodePath = await resolveDirectory(episode: episode);
    final downloadPath = await resolveDirectory(episode: episode, full: true);

    // Ensure the download directory exists
    await createDownloadDirectory(episode);

    var ext = downloadExtension(episode);
    final String url;
    if (episode.downloadUrl != null && episode.downloadUrl!.isNotEmpty) {
      // A server-copy download URL is already fully resolved (no feed
      // redirects) and may legitimately be http on a LAN server, so use
      // it as-is rather than resolving/forcing https. The server keeps MP3s.
      url = episode.downloadUrl!;
      ext ??= '.mp3';
    } else {
      final ({String url, int status, String? contentType}) found;
      try {
        found = await resolveDownload(episode.contentUrl!);
      } on IOException catch (_) {
        throw const DownloadStartException(DownloadProblem.unreachable);
      } on TimeoutException catch (_) {
        throw const DownloadStartException(DownloadProblem.unreachable);
      }
      if (found.status == HttpStatus.notFound || found.status == HttpStatus.gone) {
        throw const DownloadStartException(DownloadProblem.gone);
      }
      url = found.url;
      ext ??= extensionForContentType(found.contentType);
    }
    if (ext == null) {
      log.warning('No known media type in the address of "${episode.title}"');
      throw const DownloadStartException(DownloadProblem.unsupported);
    }

    final filename = '${_baseName(episode)}$ext';
    final path = join(downloadPath, filename);
    log.fine('Download episode (${episode.title}) $filename');

    // The system downloader adds to a file that's already there, whatever the host sends.
    final leftover = File(path);
    if (await leftover.exists() && !(resume && await supportsRange(url))) await leftover.delete();

    final taskId = await downloadManager.enqueueTask(url, downloadPath, filename, allowMobileData: allowMobileData);
    if (taskId == null) throw const DownloadStartException(DownloadProblem.unknown);

    // Update the episode with download data
    episode.filepath = episodePath;
    episode.filename = filename;
    episode.downloadTaskId = taskId;
    episode.downloadState = DownloadState.downloading;
    episode.downloadPercentage = 0;

    await repository.saveEpisode(episode);
    _underWay.add(taskId);

    final early = _early.remove(taskId);
    if (early != null) _handled = _handled.then((_) => _updateDownloadProgress(early));

    return (taskId: taskId, path: path);
  }

  /// Chapters and a transcript, for feeds that come with them.
  Future<void> _fetchExtras(Episode episode) async {
    var dirty = false;
    try {
      if (episode.hasChapters && episode.chaptersUrl != null) {
        episode.chapters = await podcastService.loadChaptersByUrl(url: episode.chaptersUrl!);
        dirty = true;
      }

      if (episode.hasTranscripts) {
        var sub = episode.transcriptUrls.firstWhereOrNull((element) => element.type == TranscriptFormat.json);
        sub ??= episode.transcriptUrls.firstWhereOrNull((element) => element.type == TranscriptFormat.subrip);
        sub ??= episode.transcriptUrls.firstWhereOrNull((element) => element.type == TranscriptFormat.html);

        if (sub != null) {
          var transcript = await podcastService.loadTranscriptByUrl(transcriptUrl: sub);
          transcript = await podcastService.saveTranscript(transcript);
          episode.transcript = transcript;
          episode.transcriptId = transcript.id;
          dirty = true;
        }
      }
    } catch (e) {
      log.info('Downloading without chapters or transcript: ${e.runtimeType}');
    }
    if (dirty) await podcastService.saveEpisode(episode);
  }

  /// A readable name for the file, made unique by the episode's id: titles in other
  /// alphabets leave nothing to tell two episodes of one day apart.
  String _baseName(Episode episode) {
    final season = episode.season > 0 ? episode.season.toString() : '';
    final epno = episode.episode > 0 ? episode.episode.toString() : '';
    var safeTitle = (episode.title ?? '')
        .toLowerCase()
        .replaceAll(RegExp(r'[^a-z0-9\s-]'), '')
        .trim()
        .replaceAll(RegExp(r'\s+'), '-')
        .replaceAll(RegExp(r'-{2,}'), '-');
    if (safeTitle.length > 60) safeTitle = safeTitle.substring(0, 60);
    safeTitle = safeTitle.replaceAll(RegExp(r'-+$'), '');
    if (safeTitle.isEmpty) safeTitle = 'episode';

    var pubDatePrefix = '';
    if (episode.publicationDate != null) {
      final d = episode.publicationDate!;
      pubDatePrefix = '${d.year}-${d.month.toString().padLeft(2, '0')}-${d.day.toString().padLeft(2, '0')}-';
    }

    final id = RegExp(r'^pinepods_(\d+)').firstMatch(episode.guid)?.group(1);
    return '$season$epno$pubDatePrefix$safeTitle${id == null ? '' : '-$id'}';
  }

  @override
  Future<Episode?> findEpisodeByTaskId(String taskId) {
    return repository.findEpisodeByTaskId(taskId);
  }

  Future<void> _updateDownloadProgress(DownloadProgress progress) async {
    final moving = progress.status == DownloadState.downloading || progress.status == DownloadState.queued;

    // How far along it is lives in memory; only changes of state are worth a write.
    if (!moving || !_underWay.contains(progress.id)) {
      final episode = await repository.findEpisodeByTaskId(progress.id);
      if (episode == null) {
        if (!moving) {
          _early[progress.id] = progress;
          if (_early.length > 20) _early.remove(_early.keys.first);
        }
        return;
      }

      if (moving) _underWay.add(progress.id);
      final percentage = progress.status == DownloadState.downloaded ? 100 : 0;
      if (episode.downloadPercentage != percentage || episode.downloadState != progress.status) {
        episode.downloadPercentage = percentage;
        episode.downloadState = progress.status;

        if (progress.status == DownloadState.downloaded) {
          final filename = await resolvePath(episode);

          // If we do not have a duration for this file - let's calculate it
          if (episode.duration == 0 && filename.toLowerCase().endsWith('.mp3')) {
            try {
              episode.duration = MP3Processor.fromFile(File(filename)).duration.inSeconds;
            } catch (e) {
              log.info('No length in "${episode.title}": ${e.runtimeType}');
            }
          }
        }

        await repository.saveEpisode(episode);
        if (progress.status == DownloadState.downloaded) unawaited(_cacheArtwork(episode));
      }
      if (!moving) _underWay.remove(progress.id);
    }

    if (!_updates.isClosed) _updates.add(progress);
  }

  /// Keeps the episode's artwork next to the audio, so covers show when the server can't be
  /// reached (#935). Episodes with the same image share one file. The download doesn't wait
  /// for it, and without it the app falls back to the address or a placeholder.
  Future<void> _cacheArtwork(Episode episode) async {
    try {
      final existing = episode.localImagePath;
      if (existing != null && existing.isNotEmpty && File(existing).existsSync()) return;

      final imageUrl = episode.imageUrl;
      if (imageUrl == null || imageUrl.isEmpty || episode.podcast == null) return;

      final dir = await resolveDirectory(episode: episode, full: true);
      final key = sha1.convert(utf8.encode(imageUrl)).toString().substring(0, 12);
      final path = join(dir, 'cover-$key${_imageExtension(imageUrl)}');
      final failedAt = _artworkFailed[path];
      if (failedAt != null && DateTime.now().difference(failedAt) < const Duration(minutes: 10)) return;

      final saved = await (_artwork[path] ??= _fetchArtwork(imageUrl, path));
      _artwork.remove(path);
      if (!saved) {
        _artworkFailed[path] = DateTime.now();
        return;
      }
      _handled = _handled
          .then((_) async {
            final row = await repository.findEpisodeByGuid(episode.guid);
            if (row == null || row.downloadState != DownloadState.downloaded) return;
            row.localImagePath = path;
            // An unchanged row isn't written, and the artwork doesn't count as a change.
            await repository.saveEpisode(row, true);
          })
          .catchError((Object e) => log.info('Could not store artwork: ${e.runtimeType}'));
    } catch (e) {
      log.info('Could not keep artwork: ${e.runtimeType}');
    }
  }

  Future<bool> _fetchArtwork(String imageUrl, String path) async {
    try {
      if (await File(path).exists()) return true;
      final response = await http.get(Uri.parse(serverImageUrl(imageUrl))).timeout(const Duration(seconds: 20));
      if (response.statusCode == 200 && response.bodyBytes.isNotEmpty) {
        await File(path).writeAsBytes(response.bodyBytes);
        return true;
      }
    } catch (e) {
      log.fine('Could not fetch episode artwork: ${e.runtimeType}');
    }
    return false;
  }

  /// Pick a file extension for a cached cover based on the source URL, defaulting
  /// to `.jpg` when it can't be inferred.
  String _imageExtension(String url) {
    final path = (Uri.tryParse(url)?.path ?? '').toLowerCase();
    if (path.endsWith('.png')) return '.png';
    if (path.endsWith('.webp')) return '.webp';
    if (path.endsWith('.jpeg')) return '.jpeg';
    if (path.endsWith('.gif')) return '.gif';
    return '.jpg';
  }
}
