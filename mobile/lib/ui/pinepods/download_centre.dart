import 'package:flutter/material.dart';
import 'package:pinepods_mobile/core/download_plan.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/download_activity.dart';
import 'package:pinepods_mobile/ui/utils/download_text.dart';
import 'package:pinepods_mobile/ui/widgets/lazy_network_image.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

void openDownloadCentre(BuildContext? context) {
  if (context == null || DownloadCentre.isOpen.value) return;
  Navigator.of(context).push(
    MaterialPageRoute<void>(
      settings: const RouteSettings(name: 'downloadcentre'),
      builder: (_) => const DownloadCentre(),
    ),
  );
}

/// Everything on its way: to this phone, and on the server.
class DownloadCentre extends StatefulWidget {
  const DownloadCentre({super.key, this.queue, this.onServer = false});

  final PhoneDownloads? queue;
  final bool onServer;

  /// The bar above the mini player steps aside while this page is up.
  static final isOpen = ValueNotifier<bool>(false);

  @override
  State<DownloadCentre> createState() => _DownloadCentreState();
}

class _DownloadCentreState extends State<DownloadCentre> {
  late bool _server = widget.onServer;
  final _serverList = GlobalKey<ServerActivityListState>();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) => DownloadCentre.isOpen.value = mounted);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.addPostFrameCallback((_) => DownloadCentre.isOpen.value = false);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final queue = widget.queue ?? PhoneDownloads.instance;
    return Scaffold(
      appBar: AppBar(
        title: Text(l.download_activity_title),
        actions: [
          if (_server) ...[
            IconButton(
              icon: const Icon(PhosphorIconsRegular.broom),
              tooltip: l.clear_finished_tasks,
              onPressed: () => _serverList.currentState?.clearFinished(),
            ),
            IconButton(
              icon: const Icon(PhosphorIconsRegular.arrowClockwise),
              tooltip: l.refresh,
              onPressed: () => _serverList.currentState?.load(),
            ),
          ],
        ],
      ),
      body: Column(
        children: [
          SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.fromLTRB(16, 4, 16, 8),
            child: Row(
              children: [
                for (final server in const [false, true])
                  Padding(
                    padding: const EdgeInsets.only(right: 8),
                    child: ConstrainedBox(
                      constraints: const BoxConstraints(minHeight: 38),
                      child: IntrinsicHeight(
                        child: FilterPill(
                          label: server ? l.on_the_server : l.on_this_phone,
                          icon: server ? PhosphorIconsRegular.cloud : PhosphorIconsRegular.deviceMobile,
                          selected: _server == server,
                          onTap: () => setState(() => _server = server),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          ),
          Expanded(
            child: _server
                ? ServerActivityList(key: _serverList)
                : queue == null
                ? const SizedBox.shrink()
                : PhoneDownloadsView(queue: queue),
          ),
        ],
      ),
    );
  }
}

/// The phone's download queue: how it's going, what's arriving, what failed, what's next.
class PhoneDownloadsView extends StatefulWidget {
  const PhoneDownloadsView({super.key, required this.queue});

  final PhoneDownloads queue;

  @override
  State<PhoneDownloadsView> createState() => _PhoneDownloadsViewState();
}

class _PhoneDownloadsViewState extends State<PhoneDownloadsView> {
  PhoneDownloads get queue => widget.queue;

  /// Podcasts the user opened or closed; the rest are open when they're alone.
  final Map<String, bool> _open = {};

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: queue,
      builder: (context, _) {
        final l = L.of(context)!;
        final groups = queue.groups;
        if (groups.isEmpty) {
          return Center(
            child: SingleChildScrollView(
              child: SoftEmptyState(
                icon: PhosphorIconsRegular.downloadSimple,
                title: l.no_phone_downloads_running,
                body: l.no_phone_downloads_running_body,
              ),
            ),
          );
        }

        final active = queue.active.toList();
        final failed = queue.failed.toList();
        final waitingGroups = groups.where((g) => g.items.any((i) => i.state == PhoneDownloadState.waiting)).toList();

        // One builder per row, so seven hundred of them cost no more than what's on screen.
        final rows = <Widget Function()>[
          () => _Overview(queue: queue),
          if (active.isNotEmpty) ...[
            () => _heading(l.downloading_now),
            for (final item in active)
              () => _ActiveRow(key: ValueKey('active-${item.episodeId}'), queue: queue, item: item),
          ],
          if (failed.isNotEmpty) ...[
            () => _heading(
              l.failed_downloads,
              count: failed.length,
              trailing: TextButton(
                style: accentTextButton(context),
                onPressed: () => queue.retry(),
                child: Text(l.retry_all),
              ),
            ),
            for (final item in failed)
              () => _FailedRow(key: ValueKey('failed-${item.episodeId}'), queue: queue, item: item),
          ],
          if (waitingGroups.isNotEmpty) () => _heading(l.up_next_downloads, count: queue.waiting.length),
        ];
        for (final group in waitingGroups) {
          final open = _open[group.key] ?? waitingGroups.length == 1;
          rows.add(
            () => _GroupRow(
              key: ValueKey('group-${group.key}'),
              queue: queue,
              group: group,
              open: open,
              onToggle: () => setState(() => _open[group.key] = !open),
            ),
          );
          if (open) {
            for (final item in group.items) {
              if (item.state != PhoneDownloadState.waiting) continue;
              rows.add(() => _WaitingRow(key: ValueKey('waiting-${item.episodeId}'), queue: queue, item: item));
            }
          }
        }

        return Scrollbar(
          child: ListView.builder(
            padding: const EdgeInsets.only(bottom: 32),
            itemCount: rows.length,
            itemBuilder: (_, i) => rows[i](),
          ),
        );
      },
    );
  }

  Widget _heading(String title, {int? count, Widget? trailing}) => SoftSectionHeader(
    title: title,
    count: count,
    padding: const EdgeInsets.fromLTRB(16, 20, 8, 6),
    trailing: [if (trailing != null) trailing],
  );
}

/// The card at the top: how far along, how fast, and what's in the way.
class _Overview extends StatelessWidget {
  const _Overview({required this.queue});

  final PhoneDownloads queue;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    final hold = queue.hold;
    final done = queue.pendingCount == 0;
    final failed = queue.failed.length;
    final card = Color.alphaBlend(softFill(theme), theme.scaffoldBackgroundColor);
    final accent = readableAccent(theme, card);
    final muted = softNeutral(theme).withValues(alpha: 0.7);

    final (icon, title) = done
        ? (failed > 0 && queue.doneCount == 0)
              ? (PhosphorIconsRegular.warningCircle, l.downloads_some_failed(failed))
              : (PhosphorIconsFill.checkCircle, l.downloads_all_done)
        : hold != null
        ? (waitIcon(hold), waitTitle(l, hold))
        : (PhosphorIconsRegular.downloadSimple, l.downloads_downloading);

    return Container(
      margin: const EdgeInsets.fromLTRB(16, 4, 16, 0),
      padding: const EdgeInsets.fromLTRB(18, 16, 18, 14),
      decoration: BoxDecoration(color: card, borderRadius: BorderRadius.circular(20)),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(icon, size: 20, color: accent),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  title,
                  style: theme.textTheme.titleSmall!.copyWith(color: accent, fontWeight: FontWeight.w700),
                ),
              ),
            ],
          ),
          const SizedBox(height: 10),
          Text(
            done ? l.downloads_finished_text(queue.doneCount) : l.downloads_of(queue.doneCount, queue.totalCount),
            style: theme.textTheme.headlineSmall!.copyWith(fontWeight: FontWeight.w700),
          ),
          const SizedBox(height: 12),
          if (!done)
            ValueListenableBuilder<int>(
              valueListenable: queue.progress,
              builder: (context, _, __) {
                final speed = queue.speed, left = queue.timeLeft;
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    LinearProgressIndicator(
                      value: queue.overallProgress,
                      minHeight: 10,
                      borderRadius: BorderRadius.circular(5),
                      color: hold == null ? accent : muted,
                      backgroundColor: softFill(theme),
                      semanticsLabel: l.downloads_downloading,
                    ),
                    const SizedBox(height: 8),
                    Text(
                      [
                        l.bytes_of(formatBytes(queue.receivedBytes), formatBytes(queue.totalBytes)),
                        if (hold == null && speed != null) l.speed_per_second(formatBytes(speed.round())),
                        if (left != null) timeLeftText(l, left),
                      ].join(' · '),
                      style: theme.textTheme.bodySmall!.copyWith(
                        color: muted,
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
                  ],
                );
              },
            )
          else
            Text(formatBytes(queue.doneBytes), style: theme.textTheme.bodySmall!.copyWith(color: muted)),
          if (hold != null) ...[const SizedBox(height: 10), _HoldNote(queue: queue, hold: hold)],
          if (hold == null && !done && Theme.of(context).platform == TargetPlatform.iOS && queue.pendingCount > 5) ...[
            const SizedBox(height: 8),
            Text(l.iphone_background_note, style: theme.textTheme.bodySmall!.copyWith(color: muted)),
          ],
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              if (!done)
                FilledButton.tonalIcon(
                  style: _pill(theme),
                  onPressed: () => queue.setPaused(!queue.paused),
                  icon: Icon(queue.paused ? PhosphorIconsFill.play : PhosphorIconsFill.pause, size: 16),
                  label: Text(queue.paused ? l.resume_all : l.pause_all),
                ),
              if (hold == WaitReason.wifi)
                FilledButton.tonalIcon(
                  style: _pill(theme),
                  onPressed: () => _confirmMobileData(context),
                  icon: const Icon(PhosphorIconsRegular.cellSignalFull, size: 16),
                  label: Text(l.use_mobile_data),
                ),
              if (hold == WaitReason.server || hold == WaitReason.host || hold == WaitReason.retry)
                FilledButton.tonalIcon(
                  style: _pill(theme),
                  onPressed: () => queue.retry(episodeId: -1),
                  icon: const Icon(PhosphorIconsRegular.arrowClockwise, size: 16),
                  label: Text(l.try_now),
                ),
              if (!done)
                TextButton(
                  style: TextButton.styleFrom(foregroundColor: softNeutral(theme), minimumSize: const Size(0, 40)),
                  onPressed: () => _confirmCancelAll(context),
                  child: Text(l.cancel_all),
                )
              else
                TextButton(
                  style: TextButton.styleFrom(foregroundColor: softNeutral(theme), minimumSize: const Size(0, 40)),
                  onPressed: queue.clearFinished,
                  child: Text(l.clear_list),
                ),
            ],
          ),
        ],
      ),
    );
  }

  static ButtonStyle _pill(ThemeData theme) => FilledButton.styleFrom(
    backgroundColor: softNeutral(theme).withValues(alpha: 0.1),
    foregroundColor: softNeutral(theme),
    minimumSize: const Size(0, 40),
    shape: const StadiumBorder(),
  );

  Future<void> _confirmMobileData(BuildContext context) async {
    final l = L.of(context)!;
    final items = queue.waiting.where((i) => !i.allowMobileData);
    final bytes = items.fold(0, (sum, i) => sum + i.remainingBytes);
    if (await _ask(
      context,
      l.use_mobile_data_title,
      l.use_mobile_data_question(items.length, formatBytes(bytes)),
      l.use_mobile_data,
      l.cancel_button_label,
    )) {
      await queue.useMobileData();
    }
  }

  Future<void> _confirmCancelAll(BuildContext context) async {
    final l = L.of(context)!;
    if (await _ask(
      context,
      l.cancel_all_title(queue.pendingCount),
      l.cancel_all_body,
      l.cancel_downloads,
      l.keep_downloading,
    )) {
      await queue.cancelAll();
    }
  }
}

Future<bool> _ask(BuildContext context, String title, String body, String yes, String no) async =>
    await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(title),
        content: Text(body),
        actions: [
          TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, false), child: Text(no)),
          TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, true), child: Text(yes)),
        ],
      ),
    ) ??
    false;

class _HoldNote extends StatelessWidget {
  const _HoldNote({required this.queue, required this.hold});

  final PhoneDownloads queue;
  final WaitReason hold;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    Widget note(String text) => Text(text, style: theme.textTheme.bodyMedium);
    return switch (hold) {
      WaitReason.paused => note(l.downloads_paused_body),
      WaitReason.offline => note(l.downloads_waiting_connection_body),
      WaitReason.wifi => note(l.downloads_waiting_wifi_body),
      WaitReason.space => FutureBuilder<int?>(
        future: queue.freeSpace(),
        builder: (context, free) => note(
          l.downloads_waiting_space_body(free.data == null ? '–' : formatBytes(free.data!), formatBytes(spareBytes)),
        ),
      ),
      WaitReason.server ||
      WaitReason.host ||
      WaitReason.retry ||
      WaitReason.turn => note(l.downloads_waiting_server_body),
    };
  }
}

class _Artwork extends StatelessWidget {
  const _Artwork(this.url, {this.size = 48});

  final String url;
  final double size;

  @override
  Widget build(BuildContext context) => ExcludeSemantics(
    child: LazyNetworkImage(imageUrl: url, width: size, height: size, borderRadius: BorderRadius.circular(size / 5)),
  );
}

class _ActiveRow extends StatelessWidget {
  const _ActiveRow({super.key, required this.queue, required this.item});

  final PhoneDownloads queue;
  final PhoneDownload item;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 8, 6, 8),
      child: Row(
        children: [
          _Artwork(item.episode.episodeArtwork, size: 56),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                _Title(item.episode.episodeTitle),
                _Sub(item.episode.podcastName),
                const SizedBox(height: 7),
                ValueListenableBuilder<int>(
                  valueListenable: queue.progress,
                  builder: (context, _, __) => Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      LinearProgressIndicator(
                        value: item.started ? item.progress : null,
                        minHeight: 5,
                        borderRadius: BorderRadius.circular(3),
                        color: readableAccent(theme, theme.scaffoldBackgroundColor),
                        backgroundColor: softFill(theme),
                      ),
                      const SizedBox(height: 4),
                      _Sub(
                        item.started
                            ? l.bytes_of(formatBytes(item.receivedBytes), formatBytes(item.expectedBytes))
                            : l.downloads_starting,
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
          IconButton(
            tooltip: l.cancel_button_label,
            icon: const Icon(PhosphorIconsRegular.x, size: 20),
            onPressed: () => queue.cancel(item.episodeId),
          ),
        ],
      ),
    );
  }
}

class _FailedRow extends StatelessWidget {
  const _FailedRow({super.key, required this.queue, required this.item});

  final PhoneDownloads queue;
  final PhoneDownload item;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 8, 6, 8),
      child: Row(
        children: [
          _Artwork(item.episode.episodeArtwork),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                _Title(item.episode.episodeTitle),
                _Sub(item.episode.podcastName),
                const SizedBox(height: 4),
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Padding(
                      padding: const EdgeInsets.only(top: 1),
                      child: Icon(PhosphorIconsRegular.warningCircle, size: 15, color: theme.colorScheme.error),
                    ),
                    const SizedBox(width: 5),
                    Expanded(
                      child: Text(
                        problemText(l, item.problem),
                        style: theme.textTheme.bodySmall!.copyWith(color: softNeutral(theme)),
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
          IconButton(
            tooltip: l.retry,
            icon: const Icon(PhosphorIconsRegular.arrowClockwise, size: 20),
            onPressed: () => queue.retry(episodeId: item.episodeId),
          ),
          IconButton(
            tooltip: l.remove,
            icon: const Icon(PhosphorIconsRegular.x, size: 20),
            onPressed: () => queue.cancel(item.episodeId),
          ),
        ],
      ),
    );
  }
}

class _GroupRow extends StatelessWidget {
  const _GroupRow({super.key, required this.queue, required this.group, required this.open, required this.onToggle});

  final PhoneDownloads queue;
  final PodcastDownloads group;
  final bool open;
  final VoidCallback onToggle;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 4),
      child: Material(
        color: softFill(theme),
        borderRadius: BorderRadius.circular(16),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: onToggle,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 10, 2, 10),
            child: Row(
              children: [
                _Artwork(group.artwork),
                const SizedBox(width: 12),
                Expanded(
                  child: ValueListenableBuilder<int>(
                    valueListenable: queue.progress,
                    builder: (context, _, __) => Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        _Title(group.name),
                        _Sub(
                          '${l.downloads_of(group.done, group.done + group.pending.length)} · '
                          '${l.size_left(formatBytes(group.pending.fold(0, (sum, i) => sum + i.remainingBytes)))}',
                        ),
                        const SizedBox(height: 6),
                        LinearProgressIndicator(
                          value: group.progress,
                          minHeight: 4,
                          borderRadius: BorderRadius.circular(2),
                          color: readableAccent(theme, theme.scaffoldBackgroundColor),
                          backgroundColor: softFill(theme),
                        ),
                      ],
                    ),
                  ),
                ),
                IconButton(
                  tooltip: l.cancel_podcast_downloads,
                  icon: const Icon(PhosphorIconsRegular.x, size: 20),
                  onPressed: () async {
                    final count = group.pending.length;
                    if (count < 2 ||
                        await _ask(
                          context,
                          l.cancel_all_title(count),
                          l.cancel_all_body,
                          l.cancel_downloads,
                          l.keep_downloading,
                        )) {
                      await queue.cancelGroup(group.key);
                    }
                  },
                ),
                Padding(
                  padding: const EdgeInsets.only(right: 10),
                  child: Icon(open ? PhosphorIconsRegular.caretUp : PhosphorIconsRegular.caretDown, size: 18),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _WaitingRow extends StatelessWidget {
  const _WaitingRow({super.key, required this.queue, required this.item});

  final PhoneDownloads queue;
  final PhoneDownload item;

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final reason = queue.waitReason(item);
    return Padding(
      padding: const EdgeInsets.fromLTRB(26, 4, 14, 4),
      child: Row(
        children: [
          Icon(waitIcon(reason), size: 18, color: Theme.of(context).hintColor),
          const SizedBox(width: 14),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                _Title(item.episode.episodeTitle, lines: 1),
                _Sub(
                  [
                    l.about_size(formatBytes(item.remainingBytes)),
                    if (reason != WaitReason.turn && queue.hold != reason) waitTitle(l, reason),
                  ].join(' · '),
                ),
              ],
            ),
          ),
          IconButton(
            tooltip: l.cancel_button_label,
            icon: const Icon(PhosphorIconsRegular.x, size: 18),
            onPressed: () => queue.cancel(item.episodeId),
          ),
        ],
      ),
    );
  }
}

class _Title extends StatelessWidget {
  const _Title(this.text, {this.lines = 2});

  final String text;
  final int lines;

  @override
  Widget build(BuildContext context) => Text(
    text,
    maxLines: lines,
    overflow: TextOverflow.ellipsis,
    style: Theme.of(context).textTheme.bodyMedium!.copyWith(fontWeight: FontWeight.w600),
  );
}

class _Sub extends StatelessWidget {
  const _Sub(this.text);

  final String text;

  @override
  Widget build(BuildContext context) => Text(
    text,
    maxLines: 1,
    overflow: TextOverflow.ellipsis,
    style: Theme.of(context).textTheme.bodySmall!.copyWith(
      color: Theme.of(context).hintColor,
      fontFeatures: const [FontFeature.tabularFigures()],
    ),
  );
}
