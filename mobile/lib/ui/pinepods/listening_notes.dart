// lib/ui/pinepods/listening_notes.dart
// Listening notes: the player's mark button, the editor sheet, the section on episode and podcast
// pages, and the page that lists every note.
import 'dart:async';
import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/notes/clip_preview.dart';
import 'package:pinepods_mobile/services/notes/listening_notes_store.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/clips.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_details.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_nav.dart';
import 'package:pinepods_mobile/ui/widgets/lazy_network_image.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:provider/provider.dart';
import 'package:share_plus/share_plus.dart';

ListeningNotesStore get _store => ListeningNotesStore.instance;

void noteSnack(ScaffoldMessengerState? messenger, String text, {bool error = false}) =>
    messenger?.showSnackBar(SnackBar(content: Text(text), backgroundColor: error ? Colors.red : null));

/// The episode in the player, when it's one the server knows.
NoteTarget? playingNoteTarget() {
  final audio = GlobalServices.pinepodsAudioService;
  final id = audio?.currentEpisodeId;
  return id == null || id <= 0 ? null : NoteTarget.episode(id, isYoutube: audio!.isYoutube);
}

double? _playerPosition(BuildContext context) {
  final player = Provider.of<AudioPlayerService>(context, listen: false);
  final position = player.playPosition?.valueOrNull?.position;
  // A tenth of a second is finer than anyone can press a button.
  return position == null ? null : (position.inMilliseconds / 100).round() / 10;
}

/// Mark where the player is. The mark is kept at once; the sheet then offers to add words or an
/// end while the episode plays on.
Future<void> markCurrentMoment(BuildContext context) async {
  final target = playingNoteTarget();
  final position = _playerPosition(context);
  if (target == null || position == null) return;
  final player = Provider.of<AudioPlayerService>(context, listen: false);
  final playing = player.nowPlaying;
  // A live stream has no moments to come back to, only itself.
  final live = player.playPosition?.valueOrNull?.live ?? false;
  final note = ListeningNote(
    clientId: ListeningNotesStore.newClientId(),
    item: target.item,
    episodeId: target.id,
    podcastId: GlobalServices.pinepodsAudioService?.currentPodcastId,
    start: live ? null : position,
    episodeTitle: playing?.title,
    podcastName: playing?.podcast,
    artwork: playing?.imageUrl,
  );
  if (live) return showNoteEditor(context, note, mode: NoteEditorMode.create);
  final messenger = ScaffoldMessenger.maybeOf(context);
  unawaited(HapticFeedback.mediumImpact());
  try {
    await _store.add(note);
  } catch (e) {
    noteSnack(messenger, L.current.listening_notes_not_saved('$e'), error: true);
    return;
  }
  if (context.mounted) await showNoteEditor(context, note, mode: NoteEditorMode.justMarked);
}

Future<void> _play(BuildContext context, ListeningNote note, double seconds) async {
  final messenger = ScaffoldMessenger.maybeOf(context);
  final player = Provider.of<AudioPlayerService>(context, listen: false);
  final audio = GlobalServices.pinepodsAudioService;
  final target = note.target;
  if (audio == null || target == null || target.isPodcast) return;
  if (audio.speakerPlaysFrom(target.id, target.isYoutube, seconds)) return;
  if (target == playingNoteTarget() && player.nowPlaying != null) {
    await player.seek(position: seconds.floor());
    await player.play();
    return;
  }
  try {
    final settings = GlobalServices.offlineActionQueue?.settingsService;
    final episode = await GlobalServices.pinepodsService!
        .getEpisodeMetadata(target.id, settings!.pinepodsUserId!, isYoutube: target.isYoutube);
    if (episode == null) throw Exception(L.current.listening_notes_gone);
    await audio.playFrom(episode, seconds);
  } catch (e) {
    noteSnack(messenger, L.current.failed_to_play_episode(e.toString()), error: true);
  }
}

Rect? shareOrigin(BuildContext context) {
  final box = context.findRenderObject() as RenderBox?;
  return box == null || !box.hasSize ? null : box.localToGlobal(Offset.zero) & box.size;
}

/// Hand [bytes] to the system's share sheet as a file. Only the last export is kept on the device.
Future<void> shareNoteFile(List<int> bytes, String name, String mimeType, Rect? origin) async {
  final folder = Directory('${(await getTemporaryDirectory()).path}/notes_export');
  if (await folder.exists()) await folder.delete(recursive: true);
  await folder.create(recursive: true);
  final file = File('${folder.path}/$name');
  await file.writeAsBytes(bytes);
  await SharePlus.instance.share(ShareParams(
    files: [XFile(file.path, mimeType: mimeType)],
    subject: name,
    sharePositionOrigin: origin,
  ));
}

enum NoteEditorMode { create, edit, justMarked }

/// The sheet for a note's words and times. Playback goes on behind it.
Future<void> showNoteEditor(BuildContext context, ListeningNote note, {required NoteEditorMode mode}) =>
    showModalBottomSheet<void>(
      context: context,
      useRootNavigator: true,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (context) => NoteEditor(note: note, mode: mode),
    );

class NoteEditor extends StatefulWidget {
  final ListeningNote note;
  final NoteEditorMode mode;

  const NoteEditor({super.key, required this.note, required this.mode});

  @override
  State<NoteEditor> createState() => _NoteEditorState();
}

class _NoteEditorState extends State<NoteEditor> {
  late final _text = TextEditingController(text: widget.note.text);
  late final _start = TextEditingController(text: _field(widget.note.start));
  late final _end = TextEditingController(text: _field(widget.note.end));
  String? _problem;
  bool _busy = false;

  static String _field(double? seconds) => seconds == null ? '' : editableNoteTime(seconds);

  @override
  void dispose() {
    _text.dispose();
    _start.dispose();
    _end.dispose();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() action) async {
    setState(() {
      _busy = true;
      _problem = null;
    });
    try {
      await action();
      if (mounted) Navigator.of(context).pop();
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _problem = L.of(context)!.listening_notes_not_saved('$e');
        });
      }
    }
  }

  void _save() {
    final l = L.of(context)!;
    final text = _text.text.trim();
    double? start, end;
    if (widget.note.isTimed) {
      start = parseNoteTime(_start.text);
      final wantsEnd = _end.text.trim().isNotEmpty;
      end = wantsEnd ? parseNoteTime(_end.text) : null;
      if (start == null || (wantsEnd && end == null)) return setState(() => _problem = l.listening_notes_bad_time);
      if (end != null && end <= start) return setState(() => _problem = l.listening_notes_bad_end);
    } else if (text.isEmpty) {
      return setState(() => _problem = l.listening_notes_needs_text);
    }

    final note = widget.note;
    unawaited(_run(() => widget.mode == NoteEditorMode.create
        ? _store.add(ListeningNote(
            clientId: note.clientId,
            item: note.item,
            episodeId: note.episodeId,
            podcastId: note.podcastId,
            start: start,
            end: end,
            text: text,
            episodeTitle: note.episodeTitle,
            podcastName: note.podcastName,
            artwork: note.artwork,
          ))
        : _store.update(note, start: start, end: end, text: text)));
  }

  String _title(AppLocalizations l) {
    if (widget.mode == NoteEditorMode.justMarked) return l.listening_notes_marked;
    if (widget.mode == NoteEditorMode.edit) return l.listening_notes_edit;
    if (widget.note.isHighlight) return l.listening_notes_new_highlight;
    return widget.note.item == NoteItem.podcast ? l.listening_notes_new_on_podcast : l.listening_notes_new_on_episode;
  }

  Widget _timeField(AppLocalizations l, String label, TextEditingController controller, {String? hint}) => Expanded(
        child: TextField(
          controller: controller,
          keyboardType: TextInputType.datetime,
          decoration: InputDecoration(
            labelText: label,
            hintText: hint,
            // Only the episode in the player has a position to take.
            suffixIcon: playingNoteTarget() == widget.note.target
                ? IconButton(
                    icon: const Icon(PhosphorIconsRegular.mapPinLine),
                    tooltip: l.listening_notes_use_position,
                    onPressed: () {
                      final position = _playerPosition(context);
                      if (position != null) controller.text = editableNoteTime(position);
                    },
                  )
                : null,
          ),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    return SafeArea(
      child: SingleChildScrollView(
        padding: EdgeInsets.fromLTRB(20, 0, 20, 16 + MediaQuery.viewInsetsOf(context).bottom),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(_title(l), style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold)),
            const SizedBox(height: 2),
            Text(l.listening_notes_private, style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
            const SizedBox(height: 16),
            TextField(
              controller: _text,
              minLines: 2,
              maxLines: 6,
              maxLength: 10000,
              textCapitalization: TextCapitalization.sentences,
              autofocus: !widget.note.isTimed,
              buildCounter: (context, {required currentLength, required isFocused, maxLength}) => null,
              decoration: InputDecoration(
                labelText: widget.note.isTimed ? l.listening_notes_text_optional : l.listening_notes_text,
              ),
            ),
            if (widget.note.isTimed) ...[
              const SizedBox(height: 12),
              Row(
                children: [
                  _timeField(l, l.listening_notes_start, _start),
                  const SizedBox(width: 12),
                  _timeField(l, l.listening_notes_end, _end, hint: l.listening_notes_end_hint),
                ],
              ),
            ],
            if (_problem != null) ...[
              const SizedBox(height: 12),
              Text(_problem!, style: TextStyle(color: theme.colorScheme.error)),
            ],
            const SizedBox(height: 16),
            Row(
              children: [
                if (widget.mode != NoteEditorMode.create)
                  TextButton(
                    onPressed: _busy ? null : () => _run(() => _store.delete(widget.note)),
                    child: Text(l.listening_notes_delete, style: TextStyle(color: theme.colorScheme.error)),
                  ),
                const Spacer(),
                TextButton(onPressed: () => Navigator.of(context).pop(), child: Text(l.close_button_label)),
                const SizedBox(width: 8),
                FilledButton(onPressed: _busy ? null : _save, child: Text(l.save)),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

/// One note: tap to play from it, menu to edit, delete or share its audio.
class NoteTile extends StatefulWidget {
  final ListeningNote note;

  /// Called after a change made from the tile.
  final VoidCallback? onChanged;

  const NoteTile({super.key, required this.note, this.onChanged});

  @override
  State<NoteTile> createState() => _NoteTileState();
}

class _NoteTileState extends State<NoteTile> {
  bool _cutting = false;

  Future<void> _delete() async {
    final l = L.of(context)!;
    final messenger = ScaffoldMessenger.maybeOf(context);
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(l.listening_notes_delete_title),
        content: Text(l.listening_notes_delete_message),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
          TextButton(onPressed: () => Navigator.pop(context, true), child: Text(l.listening_notes_delete)),
        ],
      ),
    );
    if (confirmed != true) return;
    try {
      await _store.delete(widget.note);
      widget.onChanged?.call();
    } catch (e) {
      noteSnack(messenger, L.current.listening_notes_not_saved('$e'), error: true);
    }
  }

  Future<void> _shareAudio() async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    final origin = shareOrigin(context);
    final service = GlobalServices.pinepodsService;
    if (service == null || _cutting) return;
    setState(() => _cutting = true);
    noteSnack(messenger, L.of(context)!.listening_notes_preparing_audio);
    try {
      final audio = await service.highlightAudio(widget.note.id!);
      await shareNoteFile(audio, 'highlight-${widget.note.id}.mp3', 'audio/mpeg', origin);
    } on TimeoutException {
      noteSnack(messenger, L.current.listening_notes_audio_timeout, error: true);
    } catch (e) {
      noteSnack(messenger, L.current.listening_notes_export_failed('$e'), error: true);
    } finally {
      if (mounted) setState(() => _cutting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final note = widget.note;
    final start = note.start, end = note.end;
    final playable = start != null && note.available;
    final heading = start == null
        ? (note.item == NoteItem.podcast ? l.listening_notes_whole_podcast : l.listening_notes_whole_episode)
        : end == null
            ? formatNoteTime(start)
            : '${formatNoteTime(start)} – ${formatNoteTime(end)}';

    return InkWell(
      borderRadius: BorderRadius.circular(10),
      onTap: playable ? () => _play(context, note, start) : null,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(4, 6, 0, 6),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Padding(
              padding: const EdgeInsets.only(top: 10),
              child: Icon(
                note.isClip
                    ? PhosphorIconsRegular.scissors
                    : note.isHighlight
                    ? PhosphorIconsRegular.highlighter
                    : note.isTimed
                        ? PhosphorIconsRegular.flag
                        : PhosphorIconsRegular.notePencil,
                size: 20,
                color: readableAccent(theme, theme.scaffoldBackgroundColor),
              ),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Padding(
                padding: const EdgeInsets.only(top: 10, bottom: 4),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      heading,
                      semanticsLabel: playable ? l.listening_notes_play_from(heading) : null,
                      style: theme.textTheme.titleSmall!.copyWith(
                        fontWeight: FontWeight.w600,
                        color: start == null ? theme.hintColor : null,
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
                    if (note.isClip && note.title != note.episodeTitle && note.title!.isNotEmpty)
                      Text(note.title!, style: theme.textTheme.bodyMedium!.copyWith(fontWeight: FontWeight.w600)),
                    if (note.text.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 4),
                        child: Text(note.text, style: theme.textTheme.bodyMedium),
                      ),
                    if ((note.transcript ?? '').isNotEmpty)
                      Container(
                        margin: const EdgeInsets.only(top: 6),
                        padding: const EdgeInsets.only(left: 10),
                        decoration: BoxDecoration(border: Border(left: BorderSide(color: theme.dividerColor, width: 2))),
                        child: Text(
                          note.transcript!,
                          style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor, fontStyle: FontStyle.italic),
                        ),
                      ),
                    if (note.pending)
                      Padding(
                        padding: const EdgeInsets.only(top: 4),
                        child: Text(l.listening_notes_waiting,
                            style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
                      ),
                  ],
                ),
              ),
            ),
            if (_cutting)
              const Padding(
                padding: EdgeInsets.all(14),
                child: SizedBox(width: 20, height: 20, child: CircularProgressIndicator(strokeWidth: 2)),
              )
            else
              PopupMenuButton<VoidCallback>(
                tooltip: l.more_label,
                icon: const Icon(PhosphorIconsRegular.dotsThreeVertical, size: 20),
                onSelected: (action) => action(),
                itemBuilder: (context) => [
                  PopupMenuItem(
                    value: () async {
                      note.isClip
                          ? await showClipEditor(this.context, note)
                          : await showNoteEditor(this.context, note, mode: NoteEditorMode.edit);
                      widget.onChanged?.call();
                    },
                    child: Text(note.isClip ? l.clips_edit : l.listening_notes_edit),
                  ),
                  if (note.isHighlight && (note.available || (note.share?.isLive ?? false)) && !note.pending && _store.clips)
                    PopupMenuItem(
                      value: () => note.isClip ? showClipShare(this.context, note) : clipFromHighlight(this.context, note),
                      child: Text(note.isClip ? l.clips_share : l.clips_make_from_highlight),
                    ),
                  if (note.isHighlight && note.available && !note.pending)
                    PopupMenuItem(value: _shareAudio, child: Text(l.listening_notes_share_audio)),
                  PopupMenuItem(value: _delete, child: Text(l.listening_notes_delete)),
                ],
              ),
          ],
        ),
      ),
    );
  }
}

/// The notes on one episode, video or podcast, with a button to add one. Hidden when the server
/// has no notes.
class NotesSection extends StatefulWidget {
  final NoteTarget target;
  final String? title;
  final String? podcastName;
  final String? artwork;

  const NotesSection({super.key, required this.target, this.title, this.podcastName, this.artwork});

  @override
  State<NotesSection> createState() => _NotesSectionState();
}

class _NotesSectionState extends State<NotesSection> {
  @override
  void initState() {
    super.initState();
    unawaited(_store.load(widget.target));
  }

  @override
  void didUpdateWidget(NotesSection old) {
    super.didUpdateWidget(old);
    if (old.target != widget.target) unawaited(_store.load(widget.target));
  }

  void _add() {
    final target = widget.target;
    unawaited(showNoteEditor(
      context,
      ListeningNote(
        clientId: ListeningNotesStore.newClientId(),
        item: target.item,
        episodeId: target.isPodcast ? null : target.id,
        podcastId: target.isPodcast ? target.id : null,
        episodeTitle: target.isPodcast ? null : widget.title,
        podcastName: widget.podcastName,
        artwork: widget.artwork,
      ),
      mode: NoteEditorMode.create,
    ));
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    return ListenableBuilder(
      listenable: _store,
      builder: (context, _) {
        if (_store.unsupported) return const SizedBox.shrink();
        final notes = _store.on(widget.target);
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            const SizedBox(height: 20),
            Row(
              children: [
                Expanded(
                  child: Text(l.listening_notes_mine,
                      style: theme.textTheme.titleMedium!.copyWith(fontWeight: FontWeight.bold)),
                ),
                TextButton.icon(
                  onPressed: _add,
                  icon: const Icon(PhosphorIconsRegular.plus, size: 18),
                  label: Text(l.listening_notes_add),
                ),
              ],
            ),
            if (notes.isEmpty)
              Text(
                widget.target.isPodcast ? l.listening_notes_podcast_hint : l.listening_notes_episode_hint,
                style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor),
              ),
            for (final note in notes) NoteTile(key: ValueKey(note.clientId), note: note),
          ],
        );
      },
    );
  }
}

/// Neighbouring notes on the same episode or podcast. Those whose episode has left the server have
/// no id to go by, so the names count too.
List<List<ListeningNote>> groupNotes(List<ListeningNote> notes) {
  (Object?, Object?, Object?) key(ListeningNote n) => (n.target, n.episodeTitle, n.podcastName);
  final groups = <List<ListeningNote>>[];
  for (final note in notes) {
    if (groups.isNotEmpty && key(groups.last.first) == key(note)) {
      groups.last.add(note);
    } else {
      groups.add([note]);
    }
  }
  return groups;
}

/// Every note, searchable and grouped by episode.
class ListeningNotesPage extends StatefulWidget {
  const ListeningNotesPage({super.key});

  @override
  State<ListeningNotesPage> createState() => _ListeningNotesPageState();
}

class _ListeningNotesPageState extends State<ListeningNotesPage> {
  static const _pageSize = 100;

  final _search = TextEditingController();
  Timer? _typing;
  List<ListeningNote> _notes = const [];
  int _total = 0;
  bool _clipsOnly = false;
  bool _loading = true;
  bool _unsupported = false;
  String? _error;
  int _ticket = 0;
  int _seenRevision = 0;

  @override
  void initState() {
    super.initState();
    _seenRevision = _store.revision;
    _store.addListener(_onStore);
    unawaited(_load());
  }

  @override
  void dispose() {
    _store.removeListener(_onStore);
    _typing?.cancel();
    _search.dispose();
    unawaited(ClipPreview.instance.stop());
    super.dispose();
  }

  void _onStore() {
    if (_store.revision == _seenRevision) return;
    _seenRevision = _store.revision;
    unawaited(_load());
  }

  Future<void> _load({bool more = false}) async {
    // Answers to searches that have since changed are dropped.
    final ticket = ++_ticket;
    try {
      final page = await _store.search(
        _search.text,
        clips: _clipsOnly,
        limit: more ? _pageSize : _notes.length.clamp(_pageSize, 500),
        offset: more ? _notes.length : 0,
      );
      if (!mounted || ticket != _ticket) return;
      setState(() {
        _notes = [if (more) ..._notes, ...page.notes];
        _total = page.total;
        _error = null;
        _unsupported = false;
        _loading = false;
      });
    } catch (e) {
      if (!mounted || ticket != _ticket) return;
      setState(() {
        _unsupported = e is NotesException && e.unsupported;
        _error = L.of(context)!.listening_notes_load_failed;
        _loading = false;
      });
    }
  }

  void _show({required bool clips}) {
    if (clips == _clipsOnly) return;
    unawaited(ClipPreview.instance.stop());
    setState(() {
      _clipsOnly = clips;
      _notes = const [];
      _loading = true;
    });
    unawaited(_load());
  }

  void _onSearch(String _) {
    _typing?.cancel();
    _typing = Timer(const Duration(milliseconds: 300), _load);
  }

  Future<void> _export(BuildContext anchor, String format) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    final origin = shareOrigin(anchor);
    try {
      final bytes = await GlobalServices.pinepodsService!.exportNotes(format);
      final markdown = format == 'markdown';
      await shareNoteFile(bytes, markdown ? 'listening-notes.md' : 'listening-notes.json',
          markdown ? 'text/markdown' : 'application/json', origin);
    } catch (e) {
      noteSnack(messenger, L.current.listening_notes_export_failed('$e'), error: true);
    }
  }

  Future<void> _open(ListeningNote note) async {
    final target = note.target;
    if (target == null || target.isPodcast) return;
    final messenger = ScaffoldMessenger.maybeOf(context);
    final navigator = Navigator.of(context);
    try {
      final settings = GlobalServices.offlineActionQueue!.settingsService;
      final episode = await GlobalServices.pinepodsService!
          .getEpisodeMetadata(target.id, settings.pinepodsUserId!, isYoutube: target.isYoutube);
      if (episode == null) throw Exception(L.current.listening_notes_gone);
      await navigator.push(MaterialPageRoute<void>(builder: (_) => PinepodsEpisodeDetails(initialEpisode: episode)));
    } catch (e) {
      noteSnack(messenger, '$e', error: true);
    }
  }

  Widget _group(BuildContext context, List<ListeningNote> group) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final first = group.first;
    final podcast = first.podcastName ?? '';
    final onPodcast = first.item == NoteItem.podcast;
    final openPodcast = first.available && first.podcastId != null
        ? () => navigateToPodcastById(context, first.podcastId, fallbackTitle: podcast)
        : null;
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 8, 8, 8),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          InkWell(
            borderRadius: BorderRadius.circular(10),
            onTap: !first.available
                ? null
                : onPodcast
                    ? openPodcast
                    : () => _open(first),
            child: Row(
              children: [
                LazyNetworkImage(
                  imageUrl: first.artwork ?? '',
                  width: 48,
                  height: 48,
                  borderRadius: BorderRadius.circular(8),
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        onPodcast ? podcast : first.episodeTitle ?? '',
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.bold),
                      ),
                      if (!onPodcast && podcast.isNotEmpty)
                        InkWell(
                          onTap: openPodcast,
                          child: Padding(
                            padding: const EdgeInsets.symmetric(vertical: 4),
                            child: Text(podcast,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
                          ),
                        ),
                      if (!first.available)
                        Text(l.listening_notes_gone, style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
                    ],
                  ),
                ),
              ],
            ),
          ),
          for (final note in group) NoteTile(key: ValueKey(note.clientId), note: note),
          const Divider(),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final waiting = {
      if (!_clipsOnly)
        for (final n in _store.pendingMatching(_search.text)) n.clientId: n,
    };
    final notes = [...waiting.values, for (final n in _notes) if (!waiting.containsKey(n.clientId)) n];
    final groups = groupNotes(notes);

    final Widget body;
    if (_loading) {
      body = const Center(child: CircularProgressIndicator());
    } else if (_unsupported) {
      body = SoftEmptyState(icon: PhosphorIconsRegular.notePencil, title: l.listening_notes_unsupported);
    } else {
      body = RefreshIndicator(
        onRefresh: _load,
        child: ListView(
          children: [
            if (_error != null)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
                child: Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
              ),
            if (groups.isEmpty && _error == null)
              _clipsOnly && _search.text.trim().isEmpty
                  ? SoftEmptyState(icon: PhosphorIconsRegular.scissors, title: l.clips_empty_title, body: l.clips_empty_body)
                  : _search.text.trim().isEmpty
                  ? SoftEmptyState(
                      icon: PhosphorIconsRegular.notePencil,
                      title: l.listening_notes_empty_title,
                      body: l.listening_notes_empty_body,
                    )
                  : SoftEmptyState(icon: PhosphorIconsRegular.magnifyingGlass, title: l.listening_notes_no_matches),
            if (_clipsOnly)
              for (final clip in notes) ClipTile(key: ValueKey(clip.clientId), clip: clip)
            else
              for (final group in groups) _group(context, group),
            if (_notes.length < _total)
              Center(child: TextButton(onPressed: () => _load(more: true), child: Text(l.listening_notes_more))),
          ],
        ),
      );
    }

    return Scaffold(
      appBar: AppBar(
        title: Text(l.listening_notes_title),
        actions: [
          if (_notes.isNotEmpty)
            Builder(
              builder: (anchor) => PopupMenuButton<String>(
                tooltip: l.listening_notes_export,
                icon: const Icon(PhosphorIconsRegular.export),
                onSelected: (format) => _export(anchor, format),
                itemBuilder: (context) => [
                  PopupMenuItem(value: 'markdown', child: Text(l.listening_notes_export_markdown)),
                  PopupMenuItem(value: 'json', child: Text(l.listening_notes_export_json)),
                ],
              ),
            ),
        ],
        bottom: PreferredSize(
          preferredSize: Size.fromHeight(_store.clips ? 108 : 64),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                TextField(
                  controller: _search,
                  onChanged: _onSearch,
                  textInputAction: TextInputAction.search,
                  decoration: InputDecoration(
                    isDense: true,
                    hintText: l.listening_notes_search,
                    prefixIcon: const Icon(PhosphorIconsRegular.magnifyingGlass, size: 20),
                  ),
                ),
                if (_store.clips) ...[
                  const SizedBox(height: 10),
                  SizedBox(
                    height: 34,
                    child: Row(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                      FilterPill(
                        icon: PhosphorIconsRegular.notePencil,
                        label: l.clips_all_notes,
                        selected: !_clipsOnly,
                        onTap: () => _show(clips: false),
                      ),
                      const SizedBox(width: 8),
                      FilterPill(
                        icon: PhosphorIconsRegular.scissors,
                        label: l.clips,
                        selected: _clipsOnly,
                        onTap: () => _show(clips: true),
                      ),
                    ]),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
      body: body,
    );
  }
}
