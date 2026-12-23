import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/entities/queue_order.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/auto_download/queue_download_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_episode_card.dart' show humanDuration;
import 'package:provider/provider.dart';

/// The loaded episode, when it has a server id.
({int episodeId, bool isYoutube})? _loadedEpisode() {
  final audio = GlobalServices.pinepodsAudioService;
  final id = audio?.currentEpisodeId;
  return id == null ? null : (episodeId: id, isYoutube: audio!.isYoutube);
}

/// Menu of queue orders. The server does the sorting; [onChanged] reloads the list after it.
class QueueSortButton extends StatelessWidget {
  final PinepodsService service;

  /// The whole queue as it is now, for undo.
  final List<PinepodsEpisode> episodes;
  final Future<void> Function() onChanged;

  const QueueSortButton({super.key, required this.service, required this.episodes, required this.onChanged});

  Future<void> _sort(BuildContext context, QueueOrder order) async {
    final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    final userId = settings.pinepodsUserId;
    if (userId == null) return;
    final messenger = ScaffoldMessenger.of(context);
    final before = [for (final e in episodes) (episodeId: e.episodeId, isYoutube: e.isYoutube)];

    Future<void> reload() async {
      await onChanged();
      if (!context.mounted) return;
      // Which episodes are at the top decides which are kept downloaded.
      await QueueDownloadService.syncQueueDownloads(context: context, pinepodsService: service, userId: userId);
    }

    try {
      if (!await service.sortQueue(userId, order, playing: _loadedEpisode())) {
        messenger.showSnackBar(SnackBar(content: Text(L.current.queue_sort_needs_update)));
        return;
      }
    } catch (_) {
      messenger.showSnackBar(SnackBar(content: Text(L.current.failed_to_update_queue_order)));
      return;
    }
    messenger.hideCurrentSnackBar();
    messenger.showSnackBar(SnackBar(
      content: Text(L.current.queue_order_changed),
      duration: const Duration(seconds: 6),
      persist: false,
      action: SnackBarAction(
        label: L.current.inbox_undo,
        onPressed: () async {
          if (await service.reorderQueue(userId, before)) {
            await reload();
          } else {
            messenger.showSnackBar(SnackBar(content: Text(L.current.failed_to_update_queue_order)));
          }
        },
      ),
    ));
    await reload();
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    PopupMenuItem<QueueOrder> item(QueueOrder order, String label) => PopupMenuItem(value: order, child: Text(label));
    return PopupMenuButton<QueueOrder>(
      tooltip: l.queue_sort,
      icon: const Icon(PhosphorIconsRegular.shuffle),
      enabled: episodes.length > 1,
      onSelected: (order) => _sort(context, order),
      itemBuilder: (context) => [
        item(QueueOrder.shuffle, l.queue_shuffle),
        PopupMenuItem(
          value: QueueOrder.smartShuffle,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(l.queue_smart_shuffle),
              Text(l.queue_smart_shuffle_description, style: Theme.of(context).textTheme.bodySmall),
            ],
          ),
        ),
        const PopupMenuDivider(),
        item(QueueOrder.newestFirst, l.sort_newest_first),
        item(QueueOrder.oldestFirst, l.sort_oldest_first),
        item(QueueOrder.shortestFirst, l.sort_shortest_first),
        item(QueueOrder.longestFirst, l.sort_longest_first),
        const PopupMenuDivider(),
        item(QueueOrder.byPodcast, l.group_by_podcast),
        item(QueueOrder.byPriority, l.sort_by_priority),
      ],
    );
  }
}

/// "5h 20m left": the listening time left in [episodes], following the playing one.
class QueueTimeLeft extends StatelessWidget {
  final List<PinepodsEpisode> episodes;

  const QueueTimeLeft({super.key, required this.episodes});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return StreamBuilder<PositionState>(
      stream: Provider.of<AudioPlayerService>(context, listen: false).playPosition,
      builder: (context, snapshot) {
        final loaded = _loadedEpisode();
        final position = snapshot.data?.position;
        final left = queueTimeLeft(
          episodes,
          playing: loaded == null || position == null || position == Duration.zero
              ? null
              : (episodeId: loaded.episodeId, isYoutube: loaded.isYoutube, position: position),
        );
        return Text(
          L.of(context)!.time_left(humanDuration(left.inSeconds)),
          style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor),
        );
      },
    );
  }
}
