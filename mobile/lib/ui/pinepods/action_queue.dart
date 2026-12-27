// lib/ui/pinepods/action_queue.dart
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/entities/pending_action.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/ui/widgets/platform_progress_indicator.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/l10n/L.dart';

/// Shows the offline "outbox" — episode interactions (progress, completion,
/// saved, queue) that were recorded while offline and are waiting to sync to
/// the PinePods server. Lets the user trigger a manual sync.
class ActionQueue extends StatefulWidget {
  const ActionQueue({super.key});

  @override
  State<ActionQueue> createState() => _ActionQueueState();
}

class _ActionQueueState extends State<ActionQueue> {
  late final Repository _repository;
  List<PendingAction> _actions = [];
  final Map<int, String> _titleCache = {};
  bool _loading = true;
  bool _syncing = false;

  @override
  void initState() {
    super.initState();
    _repository = Provider.of<PodcastBloc>(context, listen: false).podcastService.repository;
    _load();
  }

  Future<void> _load() async {
    setState(() => _loading = true);
    final actions = await _repository.getPendingActions();

    // Resolve episode titles from local downloads where possible.
    for (final a in actions) {
      if (!_titleCache.containsKey(a.episodeId)) {
        final ep = await _repository.findEpisodeByGuid('pinepods_${a.episodeId}');
        if (ep?.title != null) {
          _titleCache[a.episodeId] = ep!.title!;
        }
      }
    }

    if (mounted) {
      setState(() {
        _actions = actions;
        _loading = false;
      });
    }
  }

  Future<void> _syncNow() async {
    final queue = GlobalServices.offlineActionQueue;
    if (queue == null) return;

    setState(() => _syncing = true);
    await queue.flush();
    await _load();
    if (mounted) {
      setState(() => _syncing = false);
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: Text(_actions.isEmpty ? L.of(context)!.all_actions_synced : L.of(context)!.actions_still_pending(_actions.length)),
          duration: const Duration(seconds: 2),
        ),
      );
    }
  }

  IconData _iconFor(PendingActionType type) {
    switch (type) {
      case PendingActionType.recordPosition:
      case PendingActionType.addHistory:
        return PhosphorIconsRegular.circleNotch;
      case PendingActionType.markCompleted:
        return PhosphorIconsFill.checkCircle;
      case PendingActionType.markUncompleted:
        return PhosphorIconsRegular.prohibit;
      case PendingActionType.saveEpisode:
        return PhosphorIconsRegular.bookmarkSimple;
      case PendingActionType.removeSaved:
        return PhosphorIconsFill.bookmarkSimple;
      case PendingActionType.queue:
        return PhosphorIconsRegular.queue;
      case PendingActionType.addNote:
        return PhosphorIconsRegular.notePencil;
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: Text(L.of(context)!.action_queue_title),
        actions: [
          IconButton(
            icon: const Icon(PhosphorIconsRegular.arrowsClockwise),
            tooltip: L.of(context)!.sync_now,
            onPressed: _syncing ? null : _syncNow,
          ),
        ],
      ),
      body: _loading
          ? const Center(child: PlatformProgressIndicator())
          : RefreshIndicator(
              onRefresh: _load,
              child: _actions.isEmpty
                  ? ListView(
                      children: [
                        SizedBox(height: MediaQuery.of(context).size.height * 0.3),
                        Icon(PhosphorIconsRegular.cloudCheck, size: 64, color: Colors.green[400]),
                        const SizedBox(height: 16),
                        Center(
                          child: Text(L.of(context)!.everything_synced,
                              style: Theme.of(context).textTheme.titleMedium),
                        ),
                        const SizedBox(height: 8),
                        Center(
                          child: Text(
                            L.of(context)!.action_queue_empty_body,
                            textAlign: TextAlign.center,
                            style: Theme.of(context).textTheme.bodySmall,
                          ),
                        ),
                      ],
                    )
                  : Column(
                      children: [
                        if (_syncing) const LinearProgressIndicator(),
                        Expanded(
                          child: ListView.separated(
                            itemCount: _actions.length,
                            separatorBuilder: (context, index) => const Divider(height: 1),
                            itemBuilder: (context, index) {
                              final a = _actions[index];
                              final title = a.payload['episode_title'] as String? ??
                                  a.payload['podcast_name'] as String? ??
                                  _titleCache[a.episodeId] ??
                                  L.of(context)!.episode_number(a.episodeId);
                              return ListTile(
                                leading: Icon(_iconFor(a.type), color: Theme.of(context).primaryColor),
                                title: Text(a.description),
                                subtitle: Text(
                                  title,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                ),
                                trailing: a.retryCount > 0
                                    ? Tooltip(
                                        message: L.of(context)!.failed_times(a.retryCount),
                                        child: Icon(PhosphorIconsRegular.warningCircle, size: 18, color: Colors.orange[700]),
                                      )
                                    : null,
                              );
                            },
                          ),
                        ),
                      ],
                    ),
            ),
    );
  }
}
