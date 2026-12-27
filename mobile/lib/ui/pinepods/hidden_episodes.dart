// lib/ui/pinepods/hidden_episodes.dart
// Keeping unwanted episodes out of the way: hiding episodes and bringing them back, and the
// sheet that marks a podcast's back catalogue as completed.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/collection_sheets.dart' show collectionsClient;
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/labels.dart';

/// An episode as (id, is YouTube); the two number separately.
typedef EpisodeKey = (int, bool);

/// What was hidden or brought back since the app started, shared by every screen.
class HiddenEpisodes extends ChangeNotifier {
  HiddenEpisodes._();
  static final HiddenEpisodes instance = HiddenEpisodes._();

  final Map<EpisodeKey, bool> _changes = {};
  final _events = StreamController<HiddenChange>.broadcast();

  /// Each time episodes are hidden or brought back.
  Stream<HiddenChange> get events => _events.stream;

  bool isHidden(PinepodsEpisode e) => _changes[(e.episodeId, e.isYoutube)] ?? e.hidden;

  void apply(List<EpisodeKey> episodes, bool hidden) {
    for (final e in episodes) {
      _changes[e] = hidden;
    }
    _events.add(HiddenChange(episodes.toSet(), hidden));
    notifyListeners();
  }
}

class HiddenChange {
  final Set<EpisodeKey> episodes;
  final bool hidden;
  const HiddenChange(this.episodes, this.hidden);

  bool covers(PinepodsEpisode e) => episodes.contains((e.episodeId, e.isYoutube));
}

/// For screens that leave hidden episodes out.
mixin HidesEpisodes<T extends StatefulWidget> on State<T> {
  StreamSubscription<HiddenChange>? _hiddenSub;

  /// Drop the episodes from the list, or load it again when they come back.
  void onHiddenChanged(HiddenChange change);

  @override
  void initState() {
    super.initState();
    _hiddenSub = HiddenEpisodes.instance.events.listen((change) {
      if (mounted) onHiddenChanged(change);
    });
  }

  @override
  void dispose() {
    _hiddenSub?.cancel();
    super.dispose();
  }
}

/// Hide episodes or bring them back, with a snack bar that offers to undo hiding. Returns
/// whether the server agreed.
Future<bool> setEpisodesHidden(BuildContext context, List<EpisodeKey> episodes, bool hidden) async {
  final client = collectionsClient(context);
  if (client == null || episodes.isEmpty) return false;
  return _setHidden(client.$1, ScaffoldMessenger.maybeOf(context), episodes, hidden);
}

Future<bool> _setHidden(
    PinepodsService service, ScaffoldMessengerState? messenger, List<EpisodeKey> episodes, bool hidden) async {
  messenger?.hideCurrentSnackBar();
  try {
    await service.setEpisodesHidden(episodes, hidden);
  } catch (e) {
    messenger?.showSnackBar(SnackBar(content: Text(triageError(e)), backgroundColor: Colors.red));
    return false;
  }
  HiddenEpisodes.instance.apply(episodes, hidden);
  LabelStore.instance.refreshInboxCount(service);
  messenger?.showSnackBar(SnackBar(
    content: Text(hidden ? L.current.episodes_hidden(episodes.length) : L.current.episodes_unhidden(episodes.length)),
    duration: const Duration(seconds: 4),
    action: hidden
        ? SnackBarAction(
            label: L.current.inbox_undo,
            onPressed: () => _setHidden(service, messenger, episodes, false),
          )
        : null,
  ));
  return true;
}

/// What to tell the user about a failed call: older servers don't know these endpoints.
String triageError(Object e) =>
    e is ServerTooOldException ? L.current.server_needs_update : e.toString().replaceFirst('Exception: ', '');

/// Mark all of a podcast's episodes as completed, or those published before a date. Returns how
/// many were marked, or null when closed without marking any.
Future<int?> showCompleteEpisodesSheet(BuildContext context, {required int podcastId, bool beforeDate = false}) {
  final client = collectionsClient(context);
  if (client == null) return Future.value();
  return showModalBottomSheet<int>(
    context: context,
    showDragHandle: true,
    isScrollControlled: true,
    builder: (_) => CompleteEpisodesSheet(service: client.$1, podcastId: podcastId, beforeDate: beforeDate),
  );
}

class CompleteEpisodesSheet extends StatefulWidget {
  final PinepodsService service;
  final int podcastId;
  final bool beforeDate;

  const CompleteEpisodesSheet({super.key, required this.service, required this.podcastId, this.beforeDate = false});

  @override
  State<CompleteEpisodesSheet> createState() => _CompleteEpisodesSheetState();
}

class _CompleteEpisodesSheetState extends State<CompleteEpisodesSheet> {
  late bool _byDate = widget.beforeDate;
  DateTime _date = DateTime.now();
  int? _count;
  int _downloadsDeleted = 0;
  String? _error;
  bool _busy = false;
  // The latest count asked for; answers to earlier ones are dropped.
  int _asked = 0;

  DateTime? get _before => _byDate ? _date : null;

  @override
  void initState() {
    super.initState();
    _preview();
  }

  Future<void> _preview() async {
    final asked = ++_asked;
    setState(() {
      _count = null;
      _error = null;
    });
    try {
      final n = await widget.service.completePodcast(widget.podcastId, before: _before, preview: true);
      if (mounted && asked == _asked) {
        setState(() {
          _count = n.episodes;
          _downloadsDeleted = n.downloadsDeleted;
        });
      }
    } catch (e) {
      if (mounted && asked == _asked) setState(() => _error = triageError(e));
    }
  }

  void _choose(bool byDate) {
    if (byDate == _byDate) return;
    _byDate = byDate;
    _preview();
  }

  Future<void> _pickDate() async {
    final picked = await showDatePicker(
      context: context,
      initialDate: _date,
      firstDate: DateTime(1990),
      lastDate: DateTime.now().add(const Duration(days: 1)),
    );
    if (picked == null || !mounted) return;
    _byDate = true;
    _date = picked;
    _preview();
  }

  Future<void> _complete() async {
    setState(() => _busy = true);
    try {
      final n = await widget.service.completePodcast(widget.podcastId, before: _before);
      LabelStore.instance.refreshInboxCount(widget.service);
      if (mounted) Navigator.of(context).pop(n.episodes);
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _error = triageError(e);
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final count = _count;
    return SafeArea(
      child: SingleChildScrollView(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 4),
              child: Text(l.complete_episodes,
                  style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold)),
            ),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: Text(l.complete_episodes_description, style: theme.textTheme.bodySmall),
            ),
            RadioGroup<bool>(
              groupValue: _byDate,
              onChanged: (v) => _choose(v ?? false),
              child: Column(
                children: [
                  RadioListTile<bool>(value: false, title: Text(l.complete_all_episodes)),
                  RadioListTile<bool>(
                    value: true,
                    title: Text(l.complete_episodes_before),
                    secondary: TextButton(
                      onPressed: _busy ? null : _pickDate,
                      child: Text(DateFormat.yMMMd(Localizations.localeOf(context).toString()).format(_date)),
                    ),
                  ),
                ],
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
              child: Text(
                _error ?? (count == null ? l.counting_episodes : l.episodes_will_complete(count)),
                style: _error != null ? TextStyle(color: theme.colorScheme.error) : null,
              ),
            ),
            if (_error == null && count != null && _downloadsDeleted > 0)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 12),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Icon(PhosphorIconsRegular.trash, size: 18, color: theme.colorScheme.error),
                    const SizedBox(width: 8),
                    Expanded(child: Text(l.completing_deletes_downloads(_downloadsDeleted))),
                  ],
                ),
              ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
              child: FilledButton(
                onPressed: _busy || (count ?? 0) == 0 || _error != null ? null : _complete,
                child: _busy
                    ? const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2))
                    : Text(l.mark_as_completed_action),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
