import 'dart:io';

import 'package:flutter/material.dart';
import 'package:intl/intl.dart';
import 'package:permission_handler/permission_handler.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/core/download_plan.dart';
import 'package:pinepods_mobile/core/utils.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/auto_download/download_cleanup_service.dart';
import 'package:pinepods_mobile/services/download/download_device.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/download_centre.dart';
import 'package:pinepods_mobile/ui/tab_navigator.dart';
import 'package:pinepods_mobile/ui/utils/local_download_utils.dart';
import 'package:pinepods_mobile/ui/widgets/lazy_network_image.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:provider/provider.dart';

/// What the sheet needs to know about the phone before it can say what a download means.
class DownloadConditions {
  const DownloadConditions({
    this.onPhone = const {},
    this.waiting = const {},
    this.waitingBytes = 0,
    this.paused = false,
    this.space,
    this.network = NetworkKind.wifi,
    this.rate,
    this.wifiOnlySetting = false,
    this.deleteAfterDays = 0,
  });

  final Set<int> onPhone;
  final Set<int> waiting;

  /// Space the episodes already on their way still need.
  final int waitingBytes;

  /// The user paused all downloads earlier.
  final bool paused;
  final StorageSpace? space;
  final NetworkKind network;
  final double? rate;
  final bool wifiOnlySetting;
  final int deleteAfterDays;
}

/// Asks which of [episodes] to download to the phone, says what that means for its space
/// and data, and queues them. Returns whether anything was queued.
Future<bool> showPhoneDownloadSheet(
  BuildContext context, {
  required String podcastName,
  required String artwork,
  required List<PinepodsEpisode> episodes,
  int? podcastId,
  Set<int> selection = const {},
}) async {
  final queue = PhoneDownloads.instance;
  if (queue == null) return false;
  final messenger = ScaffoldMessenger.maybeOf(context);
  final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
  final repository = Provider.of<PodcastBloc>(context, listen: false).podcastService.repository;

  Future<DownloadConditions> load() async {
    final days = podcastId == null ? null : await DownloadCleanupService.getDaysOverride(podcastId);
    return DownloadConditions(
      onPhone: await LocalDownloadUtils.idsOnPhone(repository),
      waiting: queue.pendingIds,
      waitingBytes: queue.remainingBytes,
      paused: queue.paused,
      space: await DownloadDevice.space(await getStorageDirectory()),
      network: await DownloadDevice.network(),
      rate: episodes.isEmpty ? null : await queue.learnedRate(episodes.first),
      wifiOnlySetting: settings.autoDownloadWifiOnly,
      deleteAfterDays: days ?? settings.deleteDownloadsAfterDays,
    );
  }

  final chosen = await showModalBottomSheet<({List<PinepodsEpisode> episodes, bool mobileData, double? rate})>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: true,
    showDragHandle: true,
    backgroundColor: Theme.of(context).scaffoldBackgroundColor,
    shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(24))),
    builder: (_) => PhoneDownloadSheet(
      podcastName: podcastName,
      artwork: artwork,
      episodes: episodes,
      selection: selection,
      load: load,
    ),
  );
  if (chosen == null || chosen.episodes.isEmpty) return false;

  if (Platform.isAndroid && chosen.episodes.length > 1) {
    // Only for the progress notification; downloads run without it just the same.
    try {
      await Permission.notification.request();
    } catch (_) {}
  }

  await LocalDownloadUtils.keepForUser(chosen.episodes.map((e) => e.episodeId));
  final batch = await queue.add(chosen.episodes, allowMobileData: chosen.mobileData, rate: chosen.rate);
  if (batch == null) return false;

  messenger
    ?..hideCurrentSnackBar()
    ..showSnackBar(
      SnackBar(
        duration: const Duration(seconds: 8),
        persist: false,
        content: Row(
          children: [
            Expanded(child: Text(L.current.batch_added(chosen.episodes.length))),
            Builder(
              builder: (context) => TextButton(
                style: TextButton.styleFrom(foregroundColor: Theme.of(context).snackBarTheme.actionTextColor),
                onPressed: () {
                  messenger.hideCurrentSnackBar();
                  openDownloadCentre(tabNavigatorKey.currentContext);
                },
                child: Text(L.current.view_downloads),
              ),
            ),
          ],
        ),
        action: SnackBarAction(label: L.current.undo, onPressed: () => queue.undo(batch)),
      ),
    );
  return true;
}

class PhoneDownloadSheet extends StatefulWidget {
  const PhoneDownloadSheet({
    super.key,
    required this.podcastName,
    required this.artwork,
    required this.episodes,
    required this.load,
    this.selection = const {},
  });

  final String podcastName;
  final String artwork;
  final List<PinepodsEpisode> episodes;
  final Set<int> selection;
  final Future<DownloadConditions> Function() load;

  @override
  State<PhoneDownloadSheet> createState() => _PhoneDownloadSheetState();
}

class _PhoneDownloadSheetState extends State<PhoneDownloadSheet> {
  late DownloadScope _scope = widget.selection.isEmpty ? DownloadScope.latest : DownloadScope.selection;
  int _latest = defaultLatestCount;
  DateTimeRange? _dates;
  bool _mobileData = false;
  DownloadConditions? _conditions;
  Map<DownloadScope, DownloadPlan> _plans = const {};

  @override
  void initState() {
    super.initState();
    widget.load().then((conditions) {
      if (!mounted) return;
      setState(() {
        _conditions = conditions;
        _plan();
      });
    });
  }

  void _plan() {
    final c = _conditions;
    if (c == null) return;
    _plans = {
      for (final scope in _scopes)
        scope: DownloadPlan.of(
          episodesIn(
            scope,
            widget.episodes,
            latest: _latest,
            selection: widget.selection,
            from: _dates?.start,
            to: _dates?.end,
          ),
          onPhone: c.onPhone,
          waiting: c.waiting,
          freeBytes: c.space == null ? null : c.space!.free - c.waitingBytes,
          rate: c.rate,
        ),
    };
  }

  List<DownloadScope> get _scopes => [
    if (widget.selection.isNotEmpty) DownloadScope.selection,
    DownloadScope.latest,
    DownloadScope.unplayed,
    DownloadScope.dates,
    DownloadScope.everything,
  ];

  Future<void> _pickDates() async {
    final published = widget.episodes.map((e) => DateTime.tryParse(e.episodePubDate)).whereType<DateTime>();
    final now = DateTime.now();
    final first = published.fold(now, (a, b) => b.isBefore(a) ? b : a);
    final picked = await showDateRangePicker(
      context: context,
      firstDate: DateTime(first.year, first.month, first.day),
      lastDate: now,
      initialDateRange: _dates,
    );
    if (picked == null || !mounted) return;
    setState(() {
      _dates = picked;
      _scope = DownloadScope.dates;
      _plan();
    });
  }

  Future<void> _start(DownloadPlan plan, [List<PinepodsEpisode>? only]) async {
    final episodes = only ?? plan.episodes;
    final chosen = DownloadPlan.of(episodes, freeBytes: plan.freeBytes, rate: _conditions!.rate);
    if (chosen.isLarge && !await _confirmLarge(chosen)) return;
    if (mounted) {
      Navigator.pop(context, (episodes: episodes, mobileData: _mobileData, rate: _conditions!.rate));
    }
  }

  /// A download this size is never one tap away.
  Future<bool> _confirmLarge(DownloadPlan plan) async {
    final l = L.of(context)!;
    final free = plan.freeBytes;
    return await showDialog<bool>(
          context: context,
          builder: (context) => AlertDialog(
            title: Text(l.confirm_large_title(plan.count, formatBytes(plan.bytes))),
            content: Text(
              [
                if (free != null) l.confirm_large_space(formatBytes(free - plan.bytes)),
                if (_mobileData) l.confirm_large_mobile,
                l.confirm_large_body,
              ].join('\n\n'),
            ),
            actions: [
              TextButton(
                style: accentTextButton(context),
                onPressed: () => Navigator.pop(context, false),
                child: Text(l.cancel_button_label),
              ),
              FilledButton(
                key: const Key('confirmlarge'),
                style: _primary(Theme.of(context)),
                onPressed: () => Navigator.pop(context, true),
                child: Text(l.download_count_button(plan.count)),
              ),
            ],
          ),
        ) ??
        false;
  }

  static ButtonStyle _primary(ThemeData theme) =>
      FilledButton.styleFrom(backgroundColor: theme.primaryColor, foregroundColor: onColor(theme.primaryColor));

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    final plan = _plans[_scope];
    return SafeArea(
      child: ConstrainedBox(
        constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.86),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 0, 20, 12),
              child: Row(
                children: [
                  ExcludeSemantics(
                    child: LazyNetworkImage(
                      imageUrl: widget.artwork,
                      width: 48,
                      height: 48,
                      borderRadius: BorderRadius.circular(10),
                    ),
                  ),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          l.download_to_phone,
                          style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold),
                        ),
                        Text(
                          widget.podcastName,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.bodyMedium!.copyWith(color: theme.hintColor),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            if (plan == null)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 64),
                child: Center(child: CircularProgressIndicator()),
              )
            else ...[
              Flexible(
                child: SingleChildScrollView(
                  padding: const EdgeInsets.symmetric(horizontal: 16),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Padding(
                        padding: const EdgeInsets.fromLTRB(4, 0, 4, 6),
                        child: Text(
                          l.which_episodes,
                          style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.w600),
                        ),
                      ),
                      for (final scope in _scopes) _option(theme, l, scope),
                      const SizedBox(height: 12),
                      _DownloadSummary(
                        plan: plan,
                        conditions: _conditions!,
                        mobileData: _mobileData,
                        onMobileData: (v) => setState(() => _mobileData = v),
                      ),
                      const SizedBox(height: 12),
                    ],
                  ),
                ),
              ),
              _buttons(theme, l, plan),
            ],
          ],
        ),
      ),
    );
  }

  Widget _option(ThemeData theme, AppLocalizations l, DownloadScope scope) {
    final selected = scope == _scope;
    final accent = readableAccent(theme, theme.scaffoldBackgroundColor);
    final plan = _plans[scope]!;
    final unset = scope == DownloadScope.dates && _dates == null;
    final date = DateFormat.yMMMd(Localizations.localeOf(context).toString());
    final label = switch (scope) {
      DownloadScope.selection => l.scope_selected,
      DownloadScope.latest => l.scope_latest,
      DownloadScope.unplayed => l.scope_unplayed,
      DownloadScope.dates => l.scope_dates,
      DownloadScope.everything => l.scope_everything,
    };
    final detail = unset
        ? l.scope_dates_hint
        : [
            if (scope == DownloadScope.dates) '${date.format(_dates!.start)} – ${date.format(_dates!.end)}',
            l.scope_size(plan.count),
            if (plan.count > 0) l.about_size(formatBytes(plan.bytes)),
          ].join(' · ');
    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Material(
        color: selected ? accent.withValues(alpha: 0.12) : softFill(theme),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(14),
          side: BorderSide(color: selected ? accent : Colors.transparent, width: 1.5),
        ),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          key: Key('scope-${scope.name}'),
          onTap: scope == DownloadScope.dates ? _pickDates : () => setState(() => _scope = scope),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 10, 14, 10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Semantics(
                  inMutuallyExclusiveGroup: true,
                  checked: selected,
                  child: Row(
                    children: [
                      Icon(
                        selected ? PhosphorIconsFill.checkCircle : PhosphorIconsRegular.circle,
                        size: 22,
                        color: selected ? accent : theme.hintColor,
                      ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(label, style: theme.textTheme.bodyLarge!.copyWith(fontWeight: FontWeight.w600)),
                            Text(
                              detail,
                              style: theme.textTheme.bodySmall!.copyWith(
                                color: softNeutral(theme).withValues(alpha: 0.7),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                ),
                if (scope == DownloadScope.latest && selected)
                  Padding(
                    padding: const EdgeInsets.only(left: 34, top: 10, bottom: 2),
                    child: Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        for (final n in latestChoices)
                          ConstrainedBox(
                            constraints: const BoxConstraints(minHeight: 36, minWidth: 48),
                            child: IntrinsicHeight(
                              child: FilterPill(
                                label: '$n',
                                selected: n == _latest,
                                onTap: () => setState(() {
                                  _latest = n;
                                  _plan();
                                }),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _buttons(ThemeData theme, AppLocalizations l, DownloadPlan plan) {
    final fitting = plan.fits ? null : plan.fitting;
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 8, 16, 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          FilledButton.icon(
            key: const Key('startdownload'),
            style: _primary(theme).copyWith(
              minimumSize: const WidgetStatePropertyAll(Size.fromHeight(50)),
              shape: const WidgetStatePropertyAll(StadiumBorder()),
            ),
            onPressed: plan.count > 0 && plan.fits ? () => _start(plan) : null,
            icon: const Icon(PhosphorIconsRegular.downloadSimple, size: 20),
            label: Text(plan.count == 0 ? l.nothing_to_download : l.download_count_button(plan.count)),
          ),
          if (fitting != null && fitting.isNotEmpty)
            TextButton(
              key: const Key('downloadfitting'),
              style: accentTextButton(context),
              onPressed: () => _start(plan, fitting),
              child: Text(l.download_newest_that_fit(fitting.length)),
            ),
        ],
      ),
    );
  }
}

/// What the chosen episodes come to: number, size, space and data.
class _DownloadSummary extends StatelessWidget {
  const _DownloadSummary({
    required this.plan,
    required this.conditions,
    required this.mobileData,
    required this.onMobileData,
  });

  final DownloadPlan plan;
  final DownloadConditions conditions;
  final bool mobileData;
  final ValueChanged<bool> onMobileData;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    final small = theme.textTheme.bodySmall!.copyWith(color: softNeutral(theme).withValues(alpha: 0.7));
    final space = conditions.space;
    final free = plan.freeBytes;

    Widget line(IconData icon, String text, {Color? color}) => Padding(
      padding: const EdgeInsets.only(top: 6),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(icon, size: 16, color: color ?? theme.hintColor),
          const SizedBox(width: 8),
          Expanded(
            child: Text(text, style: color == null ? small : small.copyWith(color: softNeutral(theme))),
          ),
        ],
      ),
    );

    final (netIcon, netTitle, netBody) = switch (conditions.network) {
      NetworkKind.wifi => (PhosphorIconsRegular.wifiHigh, l.network_wifi, l.network_wifi_body),
      NetworkKind.mobile => (PhosphorIconsRegular.cellSignalFull, l.network_mobile, l.network_mobile_body),
      NetworkKind.metered => (PhosphorIconsRegular.cellSignalFull, l.network_metered, l.network_mobile_body),
      NetworkKind.none => (PhosphorIconsRegular.wifiSlash, l.network_none, l.network_none_body),
    };

    return Material(
      color: softFill(theme),
      borderRadius: BorderRadius.circular(18),
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Wrap(
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.end,
              children: [
                Text(
                  l.scope_size(plan.count),
                  style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.w700),
                ),
                if (plan.count > 0)
                  Text(
                    l.about_size(formatBytes(plan.bytes)),
                    style: theme.textTheme.titleMedium!.copyWith(color: softNeutral(theme).withValues(alpha: 0.7)),
                  ),
              ],
            ),
            if (plan.count > 0) Text(l.estimate_note, style: small),
            if (plan.alreadyOnPhone > 0)
              line(PhosphorIconsRegular.checkCircle, l.skipped_on_phone(plan.alreadyOnPhone)),
            if (plan.alreadyWaiting > 0) line(PhosphorIconsRegular.clock, l.skipped_waiting(plan.alreadyWaiting)),
            if (plan.unavailable > 0) line(PhosphorIconsRegular.cloud, l.skipped_unavailable(plan.unavailable)),
            const SizedBox(height: 14),
            if (space == null || free == null)
              Text(l.space_unknown, style: small)
            else ...[
              _SpaceBar(space: space, promised: conditions.waitingBytes, bytes: plan.bytes, fits: plan.fits),
              const SizedBox(height: 6),
              if (plan.fits)
                Text(
                  plan.count == 0
                      ? l.space_free_now(formatBytes(space.free))
                      : l.space_after(formatBytes(space.free), formatBytes(free - plan.bytes)),
                  style: small,
                )
              else
                line(
                  PhosphorIconsRegular.warningCircle,
                  l.space_short(formatBytes(plan.shortBy), formatBytes(spareBytes)),
                  color: theme.colorScheme.error,
                ),
              if (conditions.waitingBytes > 0)
                line(PhosphorIconsRegular.clock, l.space_promised(formatBytes(conditions.waitingBytes))),
            ],
            if (conditions.paused) line(PhosphorIconsRegular.pause, l.batch_while_paused),
            if (conditions.deleteAfterDays > 0)
              line(PhosphorIconsRegular.trashSimple, l.deleted_after_days_note(conditions.deleteAfterDays)),
            const Divider(height: 28),
            Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Icon(netIcon, size: 20, color: softNeutral(theme).withValues(alpha: 0.8)),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(netTitle, style: theme.textTheme.bodyMedium!.copyWith(fontWeight: FontWeight.w600)),
                      if (!mobileData || conditions.network == NetworkKind.none) Text(netBody, style: small),
                    ],
                  ),
                ),
              ],
            ),
            SwitchListTile(
              key: const Key('allowmobiledata'),
              contentPadding: const EdgeInsets.only(left: 32),
              title: Text(l.allow_mobile_data, style: theme.textTheme.bodyMedium),
              subtitle: Text(
                [
                  l.allow_mobile_data_body(formatBytes(plan.bytes)),
                  if (mobileData && conditions.wifiOnlySetting) l.allow_mobile_data_setting_on,
                ].join(' '),
                style: small,
              ),
              value: mobileData,
              onChanged: onMobileData,
            ),
          ],
        ),
      ),
    );
  }
}

/// The phone's storage: what's used, what this would add, what stays free.
class _SpaceBar extends StatelessWidget {
  const _SpaceBar({required this.space, required this.promised, required this.bytes, required this.fits});

  final StorageSpace space;
  final int promised;
  final int bytes;
  final bool fits;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final used = ((space.total - space.free + promised) / space.total).clamp(0.0, 1.0);
    // A sliver stays visible even when the batch is tiny next to the phone.
    final added = bytes == 0 ? 0.0 : (bytes / space.total).clamp(0.012, 1.0);
    return ExcludeSemantics(
      child: ClipRRect(
        borderRadius: BorderRadius.circular(5),
        child: SizedBox(
          height: 10,
          child: LayoutBuilder(
            builder: (context, box) => Stack(
              children: [
                Positioned.fill(child: ColoredBox(color: softFill(theme))),
                Positioned(
                  left: 0,
                  top: 0,
                  bottom: 0,
                  width: box.maxWidth * used,
                  child: ColoredBox(color: softNeutral(theme).withValues(alpha: 0.35)),
                ),
                AnimatedPositioned(
                  duration: const Duration(milliseconds: 250),
                  curve: Curves.easeOut,
                  left: box.maxWidth * (used + added > 1 ? 1 - added : used),
                  top: 0,
                  bottom: 0,
                  width: box.maxWidth * added,
                  child: ColoredBox(
                    color: fits ? readableAccent(theme, theme.scaffoldBackgroundColor) : theme.colorScheme.error,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// Asks before a longer list is downloaded to the server.
Future<bool> confirmServerDownload(BuildContext context, List<PinepodsEpisode> episodes) async {
  final missing = episodes.where((e) => !e.downloaded).toList();
  if (missing.length <= serverConfirmCount) return true;
  final l = L.of(context)!;
  final bytes = missing.fold(0, (sum, e) => sum + estimateBytes(e));
  return await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
          title: Text(l.server_bulk_title(missing.length)),
          content: Text(l.server_bulk_body(formatBytes(bytes))),
          actions: [
            TextButton(
              style: accentTextButton(context),
              onPressed: () => Navigator.pop(context, false),
              child: Text(l.cancel_button_label),
            ),
            TextButton(
              key: const Key('confirmserver'),
              style: accentTextButton(context),
              onPressed: () => Navigator.pop(context, true),
              child: Text(l.download_count_button(missing.length)),
            ),
          ],
        ),
      ) ??
      false;
}
