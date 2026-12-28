// lib/ui/pinepods/download_activity.dart
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/l10n/L.dart';

/// Recent downloads and other work on the server.
class ServerActivityList extends StatefulWidget {
  const ServerActivityList({super.key});

  @override
  State<ServerActivityList> createState() => ServerActivityListState();
}

class ServerActivityListState extends State<ServerActivityList> {
  final PinepodsService _pinepodsService = PinepodsService();
  List<DownloadTask> _tasks = [];
  bool _isLoading = true;
  String? _errorMessage;

  @override
  void initState() {
    super.initState();
    load();
  }

  Future<void> load() async {
    setState(() {
      _isLoading = true;
      _errorMessage = null;
    });

    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;

    // Server-side download activity (best effort — may be offline / logged out).
    List<DownloadTask> serverTasks = [];
    String? serverError;
    if (settings.pinepodsServer != null &&
        settings.pinepodsApiKey != null &&
        settings.pinepodsUserId != null) {
      try {
        _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
        serverTasks = await _pinepodsService.getDownloadActivity(settings.pinepodsUserId!);
      } catch (e) {
        serverError = L.current.failed_to_load_server_download_activity;
      }
    }

    final all = [...serverTasks]
      ..sort((a, b) => b.updatedAt.compareTo(a.updatedAt));

    if (!mounted) return;
    setState(() {
      _tasks = all;
      // Only surface an error if we genuinely have nothing to show.
      _errorMessage = all.isEmpty ? serverError : null;
      _isLoading = false;
    });
  }

  Future<void> _retryDownload(DownloadTask task) async {
    final episodeId = task.episodeId;
    if (episodeId == null) return;

    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final settings = settingsBloc.currentSettings;
    if (settings.pinepodsServer == null ||
        settings.pinepodsApiKey == null ||
        settings.pinepodsUserId == null) return;

    _pinepodsService.setCredentials(settings.pinepodsServer!, settings.pinepodsApiKey!);
    final userId = settings.pinepodsUserId!;

    final success = await _pinepodsService.downloadEpisode(episodeId, userId, false);

    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(success ? L.of(context)!.episode_download_queued : L.of(context)!.failed_to_queue_download),
        backgroundColor: success ? Colors.green : Colors.red,
        duration: const Duration(seconds: 2),
      ),
    );

    if (success) load();
  }

  /// A finished task the server keeps in the list.
  bool _isServerFinished(DownloadTask t) => t.isCompleted || t.isFailed;

  Future<void> clearFinished() async {
    final ok = await _pinepodsService.clearFinishedTasks();
    if (!mounted) return;
    if (ok) {
      setState(() => _tasks = _tasks.where((t) => !_isServerFinished(t)).toList());
    } else {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(L.of(context)!.failed_to_load_server_download_activity)),
      );
    }
  }

  Future<void> _dismiss(DownloadTask task) async {
    setState(() => _tasks = _tasks.where((t) => t.id != task.id).toList());
    await _pinepodsService.dismissTask(task.id);
  }

  Future<void> _cancel(DownloadTask task) async {
    final ok = await _pinepodsService.cancelTask(task.id);
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(ok ? L.of(context)!.transcription_cancelled : L.of(context)!.could_not_cancel_task)),
    );
    load();
  }

  String _relativeTime(DateTime dt) {
    final diff = DateTime.now().difference(dt);
    if (diff.inMinutes < 1) return 'just now';
    if (diff.inMinutes < 60) return L.of(context)!.minutes_ago_short(diff.inMinutes);
    if (diff.inHours < 24) return L.of(context)!.hours_ago_short(diff.inHours);
    return L.of(context)!.days_ago_short(diff.inDays);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);

    return _buildBody(theme);
  }

  Widget _buildBody(ThemeData theme) {
    if (_isLoading) {
      return const Center(child: CircularProgressIndicator());
    }

    if (_errorMessage != null) {
      return Center(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            Icon(PhosphorIconsRegular.warningCircle, size: 64, color: Colors.red[300]),
            const SizedBox(height: 16),
            Text(_errorMessage!, textAlign: TextAlign.center),
            const SizedBox(height: 16),
            ElevatedButton(onPressed: load, child: Text(L.of(context)!.retry)),
          ],
        ),
      );
    }

    if (_tasks.isEmpty) {
      return Center(
        child: SingleChildScrollView(
          child: SoftEmptyState(
            icon: PhosphorIconsRegular.cloud,
            title: L.of(context)!.no_recent_download_activity,
            body: L.of(context)!.download_activity_empty_body,
          ),
        ),
      );
    }

    return RefreshIndicator(
      onRefresh: load,
      child: ListView.separated(
        padding: const EdgeInsets.symmetric(vertical: 8),
        itemCount: _tasks.length,
        separatorBuilder: (_, __) => const Divider(height: 1),
        itemBuilder: (context, index) {
          final task = _tasks[index];
          final tile = _buildTaskTile(task, theme);
          if (!_isServerFinished(task)) return tile;
          return Dismissible(
            key: ValueKey('task-${task.id}'),
            direction: DismissDirection.endToStart,
            background: Container(
              alignment: Alignment.centerRight,
              padding: const EdgeInsets.only(right: 20),
              color: theme.colorScheme.error.withValues(alpha: 0.15),
              child: Icon(PhosphorIconsRegular.x, color: theme.colorScheme.error),
            ),
            onDismissed: (_) => _dismiss(task),
            child: tile,
          );
        },
      ),
    );
  }

  Widget _buildTaskTile(DownloadTask task, ThemeData theme) {
    final isCompleted = task.isCompleted;
    final isFailed = task.isFailed;
    final isActive = task.isActive;

    final statusIcon = isCompleted
        ? Icon(PhosphorIconsFill.checkCircle, color: Colors.green[600], size: 22)
        : isFailed
            ? Icon(PhosphorIconsFill.xCircle, color: Colors.red[600], size: 22)
            : SizedBox(
                width: 22,
                height: 22,
                child: CircularProgressIndicator(
                  value: task.progress > 0 ? task.progress / 100.0 : null,
                  strokeWidth: 2.5,
                ),
              );

    final title = task.episodeTitle ??
        (task.isTranscription ? L.of(context)!.transcript_label : null) ??
        _titleFromMessage(task.message) ??
        L.of(context)!.unknown_episode;
    // Transcriptions often carry no names; their status message says where they are.
    final subtitle = task.podcastName ?? (task.isTranscription && !isFailed ? task.message : null);
    final timeLabel = _relativeTime(task.updatedAt);

    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: statusIcon,
          ),
          const SizedBox(width: 14),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        title,
                        style: theme.textTheme.bodyMedium?.copyWith(fontWeight: FontWeight.w500),
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    const SizedBox(width: 8),
                    Text(
                      timeLabel,
                      style: theme.textTheme.bodySmall?.copyWith(color: theme.hintColor),
                    ),
                  ],
                ),
                if (subtitle != null) ...[
                  const SizedBox(height: 2),
                  Text(
                    subtitle,
                    style: theme.textTheme.bodySmall?.copyWith(color: theme.hintColor),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                ],
                if (isActive && task.progress > 0) ...[
                  const SizedBox(height: 6),
                  LinearProgressIndicator(
                    value: task.progress / 100.0,
                    minHeight: 3,
                    borderRadius: BorderRadius.circular(2),
                  ),
                ],
                if (task.isCancellable) ...[
                  const SizedBox(height: 6),
                  SizedBox(
                    height: 30,
                    child: OutlinedButton.icon(
                      onPressed: () => _cancel(task),
                      icon: const Icon(PhosphorIconsRegular.x, size: 14),
                      label: Text(L.of(context)!.cancel_queued_task, style: const TextStyle(fontSize: 12)),
                      style: OutlinedButton.styleFrom(padding: const EdgeInsets.symmetric(horizontal: 10)),
                    ),
                  ),
                ],
                if (isFailed && task.message != null) ...[
                  const SizedBox(height: 4),
                  Text(
                    task.message!,
                    style: theme.textTheme.bodySmall?.copyWith(color: Colors.red[600]),
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                  ),
                  const SizedBox(height: 6),
                  SizedBox(
                    height: 30,
                    child: OutlinedButton.icon(
                      onPressed: task.episodeId != null && !task.isTranscription ? () => _retryDownload(task) : null,
                      icon: const Icon(PhosphorIconsRegular.arrowCounterClockwise, size: 14),
                      label: Text(L.of(context)!.retry, style: const TextStyle(fontSize: 12)),
                      style: OutlinedButton.styleFrom(
                        padding: const EdgeInsets.symmetric(horizontal: 10),
                        side: BorderSide(color: theme.primaryColor),
                      ),
                    ),
                  ),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }

  // Extract a title from a status message like "Downloaded Episode Name" or "Preparing Episode Name"
  String? _titleFromMessage(String? message) {
    if (message == null) return null;
    for (final prefix in ['Downloaded ', 'Downloading ', 'Preparing ', 'Finalizing ', 'Processing ', 'Connecting to ', 'Starting download ']) { // i18n-ignore
      if (message.startsWith(prefix)) {
        return message.substring(prefix.length);
      }
    }
    return null;
  }
}
