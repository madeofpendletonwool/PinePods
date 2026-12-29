// lib/ui/pinepods/link_episode_sheet.dart
// "Add an episode from a link": paste a link, see what the server found, then
// save, queue or play it without following its podcast.
import 'package:flutter/material.dart';
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/entities/linked_episode.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/collection_sheets.dart' show collectionsClient;
import 'package:pinepods_mobile/ui/pinepods/labels.dart';
import 'package:pinepods_mobile/ui/utils/player_utils.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_image.dart';

Future<void> showLinkEpisodeSheet(BuildContext context) async {
  final client = collectionsClient(context);
  if (client == null) return;
  final play = await showModalBottomSheet<PinepodsEpisode>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: true,
    backgroundColor: Theme.of(context).scaffoldBackgroundColor,
    shape: const RoundedRectangleBorder(borderRadius: BorderRadius.vertical(top: Radius.circular(16))),
    builder: (_) => LinkEpisodeSheet(service: client.$1, userId: client.$2),
  );
  final audio = GlobalServices.pinepodsAudioService;
  if (play == null || audio == null || !context.mounted) return;
  await playPinepodsEpisodeWithOptionalFullScreen(context, audio, play);
}

/// Pops with the episode when the user chose to play it.
class LinkEpisodeSheet extends StatefulWidget {
  final PinepodsService service;
  final int userId;

  const LinkEpisodeSheet({super.key, required this.service, required this.userId});

  @override
  State<LinkEpisodeSheet> createState() => _LinkEpisodeSheetState();
}

enum _Action { play, queue, save, inbox }

class _LinkEpisodeSheetState extends State<LinkEpisodeSheet> {
  final _link = TextEditingController();
  bool _looking = false;
  LinkResult? _result;
  LinkedEpisode? _chosen;
  bool _busy = false;
  bool _actionFailed = false;
  final _done = <_Action>{};
  // An older server can't have episodes added to the inbox.
  bool _inboxOn = false;

  @override
  void dispose() {
    _link.dispose();
    super.dispose();
  }

  Future<void> _find() async {
    final url = _link.text.trim();
    if (url.isEmpty || _looking) return;
    FocusScope.of(context).unfocus();
    setState(() {
      _looking = true;
      _result = null;
      _choose(null);
    });
    final result = await widget.service.findLinkedEpisode(url, widget.userId);
    if (!mounted) return;
    setState(() {
      _looking = false;
      _result = result;
      if (!result.isPodcast && result.episodes.isNotEmpty) _choose(result.episodes.first);
    });
    if (result.episodes.isEmpty || _inboxOn) return;
    try {
      await widget.service.inInbox(const []);
      if (mounted) setState(() => _inboxOn = true);
    } catch (_) {}
  }

  void _choose(LinkedEpisode? episode) {
    _chosen = episode;
    _actionFailed = false;
    _done.clear();
  }

  Future<void> _act(_Action action) async {
    final found = _chosen;
    if (found == null || _busy) return;
    setState(() {
      _busy = true;
      _actionFailed = false;
    });
    var ok = false;
    try {
      final kept = await widget.service.keepLinkedEpisode(found, widget.userId);
      if (kept != null) {
        switch (action) {
          case _Action.play:
            if (mounted) Navigator.pop(context, kept);
            return;
          case _Action.queue:
            ok = await widget.service.queueEpisode(kept.episodeId, widget.userId, false);
          case _Action.save:
            ok = await widget.service.saveEpisode(kept.episodeId, widget.userId, false);
          case _Action.inbox:
            await widget.service.addToInbox([(kept.episodeId, false)]);
            LabelStore.instance.refreshInboxCount(widget.service);
            ok = true;
        }
      }
    } catch (_) {
      ok = false;
    }
    if (!mounted) return;
    setState(() {
      _busy = false;
      _actionFailed = !ok;
      if (ok) _done.add(action);
    });
  }

  String _problemText(AppLocalizations l, LinkProblem problem) => switch (problem) {
        LinkProblem.invalid => l.link_episode_invalid,
        LinkProblem.blocked => l.link_episode_blocked,
        LinkProblem.unreachable => l.link_episode_unreachable,
        LinkProblem.oldServer => l.link_episode_old_server,
        LinkProblem.failed => l.link_episode_failed,
      };

  /// "Mar 1, 2026 · 25m"
  String _facts(LinkedEpisode e) {
    final date = DateTime.tryParse(e.pubDate ?? '');
    final minutes = ((e.duration ?? 0) + 30) ~/ 60;
    return [
      if (date != null) DateFormat.yMMMd(Localizations.localeOf(context).toString()).format(date.toLocal()),
      if (minutes > 0) minutes < 60 ? '${minutes}m' : '${minutes ~/ 60}h ${minutes % 60}m',
    ].join(' · ');
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final result = _result;
    final chosen = _chosen;
    return Padding(
      padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
      child: SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.8),
          child: ListView(
            shrinkWrap: true,
            padding: const EdgeInsets.fromLTRB(16, 20, 16, 16),
            children: [
              Text(l.link_episode_title, style: theme.textTheme.titleLarge),
              const SizedBox(height: 12),
              Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: _link,
                      autofocus: true,
                      autocorrect: false,
                      keyboardType: TextInputType.url,
                      textInputAction: TextInputAction.search,
                      decoration: InputDecoration(labelText: l.link_episode_label, hintText: 'https://', isDense: true),
                      onSubmitted: (_) => _find(),
                    ),
                  ),
                  const SizedBox(width: 8),
                  FilledButton(onPressed: _looking ? null : _find, child: Text(l.link_episode_find)),
                ],
              ),
              const SizedBox(height: 8),
              Text(l.link_episode_hint, style: theme.textTheme.bodySmall),
              const SizedBox(height: 16),
              if (_looking)
                const Center(child: Padding(padding: EdgeInsets.all(16), child: CircularProgressIndicator()))
              else if (chosen != null)
                ..._found(l, theme, chosen)
              else if (result?.problem != null)
                Text(_problemText(l, result!.problem!), style: TextStyle(color: theme.colorScheme.error))
              else if (result != null && result.episodes.isEmpty) ...[
                Text(l.link_episode_nothing_title, style: theme.textTheme.titleMedium),
                const SizedBox(height: 4),
                Text(l.link_episode_nothing_message),
                const SizedBox(height: 8),
                // The sheet opens over the search page.
                OutlinedButton.icon(
                  onPressed: () => Navigator.pop(context),
                  icon: const Icon(PhosphorIconsRegular.magnifyingGlass),
                  label: Text(l.link_episode_search),
                ),
              ] else if (result != null) ...[
                Text(l.link_episode_pick),
                for (final e in result.episodes)
                  ListTile(
                    contentPadding: EdgeInsets.zero,
                    title: Text(e.title, maxLines: 2, overflow: TextOverflow.ellipsis),
                    subtitle: Text(_facts(e)),
                    onTap: () => setState(() => _choose(e)),
                  ),
              ],
            ],
          ),
        ),
      ),
    );
  }

  List<Widget> _found(AppLocalizations l, ThemeData theme, LinkedEpisode e) {
    final art = e.artworkUrl ?? '';
    return [
      if (_result?.isPodcast ?? false)
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: TextButton.icon(
            onPressed: () => setState(() => _choose(null)),
            icon: const Icon(PhosphorIconsRegular.arrowLeft),
            label: Text(l.link_episode_back),
          ),
        ),
      Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (art.isNotEmpty) ...[
            PodcastImage(url: art, width: 72, height: 72, borderRadius: 10),
            const SizedBox(width: 12),
          ],
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(e.title, style: theme.textTheme.titleMedium),
                if (e.podcastTitle != null) Text(e.podcastTitle!, style: theme.textTheme.bodyMedium),
                Text(_facts(e), style: theme.textTheme.bodySmall),
              ],
            ),
          ),
        ],
      ),
      if (e.description != null) ...[
        const SizedBox(height: 12),
        Text(e.description!, maxLines: 6, overflow: TextOverflow.ellipsis),
      ],
      if (e.feedUrl == null) ...[
        const SizedBox(height: 8),
        Text(l.link_episode_standalone, style: theme.textTheme.bodySmall),
      ],
      if (_actionFailed) ...[
        const SizedBox(height: 8),
        Text(l.link_episode_failed, style: TextStyle(color: theme.colorScheme.error)),
      ],
      const SizedBox(height: 16),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: [
          _button(_Action.save, PhosphorIconsRegular.bookmarkSimple, l.save, l.link_episode_saved),
          _button(_Action.queue, PhosphorIconsRegular.queue, l.queue, l.link_episode_queued),
          if (_inboxOn) _button(_Action.inbox, PhosphorIconsRegular.tray, l.inbox, l.inbox_added(1)),
          _button(_Action.play, PhosphorIconsRegular.play, l.play, l.play),
        ],
      ),
    ];
  }

  Widget _button(_Action action, IconData icon, String label, String doneLabel) {
    final done = _done.contains(action);
    return FilledButton.tonalIcon(
      onPressed: _busy || done ? null : () => _act(action),
      icon: Icon(done ? PhosphorIconsRegular.check : icon),
      label: Text(done ? doneLabel : label),
    );
  }
}
