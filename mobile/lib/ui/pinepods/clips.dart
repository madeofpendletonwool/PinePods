// Clips: highlights with a title that can be shared with a link. The player's button stores the
// last seconds at once and opens the editor; the share sheet holds the link and the files.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/notes/clip_preview.dart';
import 'package:pinepods_mobile/services/notes/listening_notes_store.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart' show NotesException;
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';
import 'package:pinepods_mobile/ui/widgets/lazy_network_image.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:provider/provider.dart';
import 'package:share_plus/share_plus.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _lengths = [15, 30, 60, 90];
const _lengthKey = 'clip_length';
const _minSeconds = 1.0;
// As the server has them.
const _maxSeconds = 600.0;
const _maxVideoSeconds = 180.0;

/// How much of the episode the editor shows either side of the clip.
const _margin = 45.0;

ListeningNotesStore get _store => ListeningNotesStore.instance;

Future<int> _usualLength() async {
  final stored = (await SharedPreferences.getInstance()).getInt(_lengthKey);
  return _lengths.contains(stored) ? stored! : 30;
}

double _tenths(double seconds) => (seconds * 10).round() / 10;

/// A tenth would cut into the next line of a transcript.
double _millis(double seconds) => (seconds * 1000).round() / 1000;

String clipTitle(ListeningNote clip) => (clip.title ?? '').isNotEmpty ? clip.title! : clip.episodeTitle ?? '';

/// Clip what was just heard while the episode plays on.
Future<void> clipCurrentMoment(BuildContext context) async {
  final player = Provider.of<AudioPlayerService>(context, listen: false);
  final target = playingNoteTarget();
  final position = player.playPosition?.valueOrNull;
  if (target == null || position == null) return;
  final messenger = ScaffoldMessenger.maybeOf(context);
  if (position.live) return noteSnack(messenger, L.of(context)!.clips_not_live, error: true);
  unawaited(HapticFeedback.mediumImpact());
  final now = _tenths(position.position.inMilliseconds / 1000);
  final length = (await _usualLength()).toDouble();
  // Right at the beginning there's nothing behind yet: take what comes.
  final (start, end) = now < 5 ? (0.0, length) : ((now - length).clamp(0.0, now), now);
  if (context.mounted) await createClip(context, target, start, end, justAdded: true);
}

/// Clip the episode in the player.
Future<void> createClip(BuildContext context, NoteTarget target, double start, double end, {bool justAdded = false}) {
  final playing = Provider.of<AudioPlayerService>(context, listen: false).nowPlaying;
  final draft = ListeningNote(
    clientId: ListeningNotesStore.newClientId(),
    item: target.item,
    episodeId: target.id,
    podcastId: GlobalServices.pinepodsAudioService?.currentPodcastId,
    start: _millis(start),
    end: _millis(end),
    episodeTitle: playing?.title,
    podcastName: playing?.podcast,
    artwork: playing?.imageUrl,
  );
  return saveClip(context, draft, justAdded: justAdded);
}

/// Store a clip and open it. Without a connection it's kept as a highlight, to be made a clip later.
Future<void> saveClip(BuildContext context, ListeningNote draft, {bool justAdded = false}) async {
  final messenger = ScaffoldMessenger.maybeOf(context);
  try {
    final clip = await _store.addClip(draft, snap: justAdded);
    if (context.mounted) await showClipEditor(context, clip, justAdded: justAdded);
  } catch (e) {
    // A proxy whose server is down answers too; only a refusal means no.
    if (e is NotesException && e.statusCode < 500) {
      return noteSnack(messenger, L.current.listening_notes_not_saved('$e'), error: true);
    }
    try {
      await _store.add(draft);
      noteSnack(messenger, L.current.clips_saved_offline);
    } catch (e) {
      noteSnack(messenger, L.current.listening_notes_not_saved('$e'), error: true);
    }
  }
}

/// Make a stored highlight a clip, then open it.
Future<void> clipFromHighlight(BuildContext context, ListeningNote note) async {
  final messenger = ScaffoldMessenger.maybeOf(context);
  try {
    final clip = await _store.updateClip(note, start: note.start!, end: note.end!, title: '');
    if (context.mounted) await showClipEditor(context, clip);
  } catch (e) {
    noteSnack(messenger, L.current.listening_notes_not_saved('$e'), error: true);
  }
}

/// The sheets' buttons, readable in every theme.
class _SheetTheme extends StatelessWidget {
  final Widget child;

  const _SheetTheme({required this.child});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final background = theme.bottomSheetTheme.modalBackgroundColor ?? theme.bottomSheetTheme.backgroundColor ?? theme.colorScheme.surface;
    return Theme(
      data: theme.copyWith(
        filledButtonTheme: FilledButtonThemeData(
          style: FilledButton.styleFrom(
            backgroundColor: theme.primaryColor,
            foregroundColor: onColor(theme.primaryColor),
            iconColor: onColor(theme.primaryColor),
          ),
        ),
        textButtonTheme: TextButtonThemeData(
          style: TextButton.styleFrom(foregroundColor: readableAccent(theme, background)),
        ),
      ),
      child: child,
    );
  }
}

/// A [FilterPill] at its usual height.
Widget _pill({required String label, required bool selected, required VoidCallback onTap, IconData? icon}) =>
    SizedBox(height: 34, child: FilterPill(label: label, selected: selected, onTap: onTap, icon: icon));

Future<void> _sheet(BuildContext context, Widget child) => showModalBottomSheet<void>(
      context: context,
      useRootNavigator: true,
      isScrollControlled: true,
      useSafeArea: true,
      showDragHandle: true,
      builder: (_) => _SheetTheme(child: child),
    );

Future<void> showClipEditor(BuildContext context, ListeningNote clip, {bool justAdded = false}) async {
  final share = await showModalBottomSheet<ListeningNote>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: true,
    useSafeArea: true,
    showDragHandle: true,
    builder: (_) => _SheetTheme(child: ClipEditor(clip: clip, justAdded: justAdded)),
  );
  await ClipPreview.instance.stop();
  if (share != null && context.mounted) await showClipShare(context, share);
}

Future<void> showClipShare(BuildContext context, ListeningNote clip) => _sheet(context, ClipShareSheet(clip: clip));

Future<bool> confirmClipDelete(BuildContext context, ListeningNote clip) async {
  final l = L.of(context)!;
  final confirmed = await showDialog<bool>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(l.clips_delete_title),
      content: Text(clip.share == null ? l.listening_notes_delete_message : l.clips_delete_shared),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
        TextButton(onPressed: () => Navigator.pop(context, true), child: Text(l.clips_delete)),
      ],
    ),
  );
  return confirmed == true;
}

void _togglePreview(BuildContext context, ListeningNote clip, double start, double end) {
  final preview = ClipPreview.instance;
  if (preview.playing == clip.clientId) {
    unawaited(preview.stop());
    return;
  }
  final messenger = ScaffoldMessenger.maybeOf(context);
  final failed = L.of(context)!.clips_cant_play;
  unawaited(preview.play(clip, start, end, Provider.of<AudioPlayerService>(context, listen: false),
      onFailed: () => noteSnack(messenger, failed, error: true)));
}

class ClipEditor extends StatefulWidget {
  final ListeningNote clip;
  final bool justAdded;

  const ClipEditor({super.key, required this.clip, this.justAdded = false});

  @override
  State<ClipEditor> createState() => _ClipEditorState();
}

class _ClipEditorState extends State<ClipEditor> {
  static const _lineHeight = 44.0;

  late double _start = widget.clip.start!;
  late double _end = widget.clip.end!;
  late (double, double) _window = _around(_start, _end);
  late final _title = TextEditingController(
      text: widget.clip.title == widget.clip.episodeTitle ? '' : widget.clip.title);
  final _scroll = ScrollController();
  List<ClipLine> _lines = const [];
  int? _length;
  String? _problem;
  bool _busy = false;

  static (double, double) _around(double start, double end) =>
      ((start - _margin).clamp(0.0, double.infinity).floorToDouble(), (end + _margin).ceilToDouble());

  @override
  void initState() {
    super.initState();
    if (widget.justAdded) _usualLength().then((l) => mounted ? setState(() => _length = l) : null);
    unawaited(_loadLines(first: true));
  }

  @override
  void dispose() {
    _title.dispose();
    _scroll.dispose();
    super.dispose();
  }

  Future<void> _loadLines({bool first = false}) async {
    final target = widget.clip.target, service = GlobalServices.pinepodsService, window = _window;
    if (target == null || service == null) return;
    try {
      final lines = await service.clipLines(target, window.$1, window.$2);
      if (!mounted || window != _window) return;
      setState(() => _lines = lines);
      if (!first) return;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        final at = lines.indexWhere((l) => l.end > _start);
        if (at > 0 && _scroll.hasClients) {
          _scroll.jumpTo((at * _lineHeight).clamp(0.0, _scroll.position.maxScrollExtent));
        }
      });
    } catch (_) {
      // Lines are a help, not a need.
    }
  }

  void _set(double start, double end) {
    start = _millis(start < 0 ? 0 : start);
    end = _millis(end);
    if (end - start < _minSeconds || (start == _start && end == _end)) return;
    if (end - start > _maxSeconds) {
      return setState(() => _problem = L.of(context)!.clips_too_long(_maxSeconds ~/ 60));
    }
    unawaited(ClipPreview.instance.stop());
    setState(() {
      _start = start;
      _end = end;
      _problem = null;
    });
    if (start < _window.$1 || end > _window.$2) {
      _window = _around(start, end);
      unawaited(_loadLines());
    }
  }

  Future<void> _pickLength(int seconds) async {
    setState(() => _length = seconds);
    _set(toLineStart((_end - seconds).clamp(0.0, _end), _lines), _end);
    await (await SharedPreferences.getInstance()).setInt(_lengthKey, seconds);
  }

  Future<void> _run(Future<ListeningNote?> Function() action) async {
    setState(() {
      _busy = true;
      _problem = null;
    });
    try {
      final share = await action();
      if (mounted) Navigator.of(context).pop(share);
    } catch (e) {
      if (mounted) {
        setState(() {
          _busy = false;
          _problem = L.of(context)!.listening_notes_not_saved('$e');
        });
      }
    }
  }

  Future<void> _save({bool share = false}) => _run(() async {
        final saved = await _store.updateClip(widget.clip, start: _start, end: _end, title: _title.text.trim());
        return share ? saved : null;
      });

  Future<void> _delete() async {
    if (!await confirmClipDelete(context, widget.clip)) return;
    await _run(() async {
      await _store.delete(widget.clip);
      return null;
    });
  }

  Widget _edge(String label, double value, void Function(double) set) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    return Expanded(
      child: Column(
        children: [
          Text(label, style: theme.textTheme.labelMedium!.copyWith(color: theme.hintColor)),
          Row(
            children: [
              IconButton(
                icon: const Icon(PhosphorIconsRegular.minus, size: 18),
                tooltip: '$label: ${l.clips_earlier}',
                onPressed: () => set(value - 1),
              ),
              Expanded(
                child: FittedBox(
                  fit: BoxFit.scaleDown,
                  child: Text(
                    editableNoteTime(value),
                    style: theme.textTheme.titleMedium!
                        .copyWith(fontWeight: FontWeight.w600, fontFeatures: const [FontFeature.tabularFigures()]),
                  ),
                ),
              ),
              IconButton(
                icon: const Icon(PhosphorIconsRegular.plus, size: 18),
                tooltip: '$label: ${l.clips_later}',
                onPressed: () => set(value + 1),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _line(ClipLine line, double? at) {
    final theme = Theme.of(context);
    final inside = line.end > _start && line.start < _end;
    final said = at != null && line.start <= at && at < line.end;
    return Semantics(
      selected: inside,
      button: true,
      child: InkWell(
        onTap: () {
          HapticFeedback.selectionClick();
          final next = clipWithLine(_start, _end, line);
          _set(next.start, next.end);
        },
        child: Container(
          constraints: const BoxConstraints(minHeight: _lineHeight),
          padding: const EdgeInsets.fromLTRB(10, 8, 12, 8),
          decoration: BoxDecoration(
            color: inside ? theme.primaryColor.withOpacity(said ? 0.3 : 0.12) : null,
            border: Border(left: BorderSide(width: 3, color: inside ? theme.primaryColor : Colors.transparent)),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(
                width: 46,
                child: Text(
                  formatNoteTime(line.start),
                  style: theme.textTheme.bodySmall!
                      .copyWith(color: theme.hintColor, height: 1.6, fontFeatures: const [FontFeature.tabularFigures()]),
                ),
              ),
              Expanded(
                child: Text(line.text, style: theme.textTheme.bodyMedium!.copyWith(color: inside ? null : theme.hintColor)),
              ),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final keyboard = MediaQuery.viewInsetsOf(context).bottom;
    return ListenableBuilder(
      listenable: ClipPreview.instance,
      builder: (context, _) {
        final at = ClipPreview.instance.positionOf(widget.clip);
        return Padding(
          padding: EdgeInsets.fromLTRB(20, 0, 20, 16 + keyboard),
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(widget.justAdded ? l.clips_added : l.clips_edit,
                    style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold)),
                const SizedBox(height: 2),
                Text(widget.clip.share == null ? l.clips_private : l.clips_is_shared,
                    style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
                const SizedBox(height: 16),
                TextField(
                  controller: _title,
                  maxLength: 200,
                  textCapitalization: TextCapitalization.sentences,
                  buildCounter: (context, {required currentLength, required isFocused, maxLength}) => null,
                  decoration: InputDecoration(
                    labelText: l.clips_title,
                    hintText: widget.clip.episodeTitle,
                    floatingLabelBehavior: FloatingLabelBehavior.always,
                  ),
                ),
                if (widget.justAdded) ...[
                  const SizedBox(height: 14),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      for (final seconds in _lengths)
                        _pill(
                          label: l.clips_seconds(seconds),
                          selected: _length == seconds,
                          onTap: () => _pickLength(seconds),
                        ),
                    ],
                  ),
                ],
                const SizedBox(height: 10),
                Row(
                  children: [
                    Tooltip(
                      message: at == null ? l.clips_play : l.clips_stop,
                      child: Material(
                        color: theme.primaryColor,
                        shape: const CircleBorder(),
                        child: InkWell(
                          customBorder: const CircleBorder(),
                          onTap: () => _togglePreview(context, widget.clip, _start, _end),
                          child: SizedBox.square(
                            dimension: 46,
                            child: Icon(
                              at == null ? PhosphorIconsFill.play : PhosphorIconsFill.stop,
                              size: 20,
                              color: onColor(theme.primaryColor),
                            ),
                          ),
                        ),
                      ),
                    ),
                    Expanded(
                      child: ClipStrip(from: _window.$1, to: _window.$2, start: _start, end: _end, at: at, onChanged: _set),
                    ),
                    SizedBox(
                      width: 44,
                      child: Text(
                        formatNoteTime(_tenths(_end - _start)),
                        textAlign: TextAlign.end,
                        style: theme.textTheme.bodySmall!.copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
                      ),
                    ),
                  ],
                ),
                Row(
                  children: [
                    _edge(l.listening_notes_start, _start, (v) => _set(v, _end)),
                    const SizedBox(width: 12),
                    _edge(l.listening_notes_end, _end, (v) => _set(_start, v)),
                  ],
                ),
                if (_lines.isNotEmpty) ...[
                  const SizedBox(height: 10),
                  Text(l.clips_pick_lines, style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
                  const SizedBox(height: 6),
                  ClipRRect(
                    borderRadius: BorderRadius.circular(14),
                    child: ColoredBox(
                      color: softFill(theme),
                      child: ConstrainedBox(
                        constraints: BoxConstraints(maxHeight: keyboard > 0 ? 100 : 220),
                        child: ListView.builder(
                          controller: _scroll,
                          shrinkWrap: true,
                          padding: EdgeInsets.zero,
                          itemCount: _lines.length,
                          itemBuilder: (context, i) => _line(_lines[i], at),
                        ),
                      ),
                    ),
                  ),
                ],
                if (_problem != null) ...[
                  const SizedBox(height: 12),
                  Text(_problem!, style: TextStyle(color: theme.colorScheme.error)),
                ],
                const SizedBox(height: 16),
                Row(
                  children: [
                    IconButton(
                      icon: Icon(PhosphorIconsRegular.trash, color: theme.colorScheme.error),
                      tooltip: l.clips_delete,
                      onPressed: _busy ? null : _delete,
                    ),
                    Expanded(
                      child: Wrap(
                        alignment: WrapAlignment.end,
                        spacing: 8,
                        children: [
                          TextButton(onPressed: _busy ? null : _save, child: Text(l.save)),
                          FilledButton.icon(
                            onPressed: _busy ? null : () => _save(share: true),
                            icon: const Icon(PhosphorIconsRegular.shareNetwork, size: 18),
                            label: Text(l.clips_share),
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}

/// The stretch of the episode around a clip, with a handle at each of its ends.
class ClipStrip extends StatelessWidget {
  final double from;
  final double to;
  final double start;
  final double end;

  /// Where the preview is.
  final double? at;
  final void Function(double start, double end) onChanged;

  const ClipStrip({
    super.key,
    required this.from,
    required this.to,
    required this.start,
    required this.end,
    required this.onChanged,
    this.at,
  });

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Stack(
      alignment: Alignment.center,
      children: [
        SliderTheme(
          data: SliderTheme.of(context).copyWith(
            trackHeight: 8,
            activeTrackColor: theme.primaryColor,
            inactiveTrackColor: softFill(theme),
            thumbColor: theme.primaryColor,
            rangeThumbShape: const RoundRangeSliderThumbShape(enabledThumbRadius: 11),
          ),
          child: RangeSlider(
            min: from,
            max: to,
            values: RangeValues(start.clamp(from, to), end.clamp(from, to)),
            semanticFormatterCallback: editableNoteTime,
            onChanged: (values) => onChanged(values.start, values.end),
          ),
        ),
        if (at != null)
          Positioned.fill(
            child: IgnorePointer(
              child: Padding(
                // The slider keeps this much free for its handles.
                padding: const EdgeInsets.symmetric(horizontal: 24),
                child: Align(
                  alignment: Alignment((((at! - from) / (to - from)) * 2 - 1).clamp(-1.0, 1.0), 0),
                  child: Container(width: 3, height: 26, decoration: BoxDecoration(
                    color: softNeutral(theme), borderRadius: BorderRadius.circular(2))),
                ),
              ),
            ),
          ),
      ],
    );
  }
}

/// A clip's link and files.
class ClipShareSheet extends StatefulWidget {
  final ListeningNote clip;

  const ClipShareSheet({super.key, required this.clip});

  @override
  State<ClipShareSheet> createState() => _ClipShareSheetState();
}

class _ClipShareSheetState extends State<ClipShareSheet> {
  late ListeningNote _clip = widget.clip;
  // Zero for no end.
  int _days = 60;
  bool _confirmed = false;
  bool _busy = false;
  bool _cutting = false;
  int? _rendering;
  String _shape = 'square';
  String _captions = 'none';
  ({bool transcript, bool uploaded}) _choices = (transcript: false, uploaded: false);
  String? _problem;

  @override
  void initState() {
    super.initState();
    unawaited(_loadCaptions());
  }

  Future<void> _loadCaptions() async {
    try {
      final choices = await GlobalServices.pinepodsService!.clipCaptions(_clip.id!);
      if (!mounted) return;
      setState(() {
        _choices = choices;
        if (choices.transcript) _captions = 'transcript';
      });
    } catch (_) {
      // Then there are none.
    }
  }

  String get _address =>
      _clip.share!.address(GlobalServices.offlineActionQueue?.settingsService.pinepodsServer ?? '');

  Future<void> _change(Future<ListeningNote> Function() action, {void Function()? then}) async {
    setState(() {
      _busy = true;
      _problem = null;
    });
    try {
      final clip = await action();
      if (!mounted) return;
      setState(() => _clip = clip);
      then?.call();
    } catch (e) {
      if (mounted) setState(() => _problem = '$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _shareLink(BuildContext anchor) {
    final origin = shareOrigin(anchor);
    unawaited(SharePlus.instance.share(ShareParams(
      text: _address,
      subject: clipTitle(_clip),
      sharePositionOrigin: origin,
    )));
  }

  Future<void> _copy() async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    final copied = L.of(context)!.clips_copied;
    await Clipboard.setData(ClipboardData(text: _address));
    noteSnack(messenger, copied);
  }

  String get _fileName {
    final name = clipTitle(_clip).replaceAll(RegExp(r'[^\p{L}\p{N}]+', unicode: true), ' ').trim();
    return name.isEmpty ? 'clip' : name.characters.take(60).string.trim();
  }

  Future<void> _shareAudio(BuildContext anchor) async {
    final origin = shareOrigin(anchor);
    setState(() {
      _cutting = true;
      _problem = null;
    });
    try {
      final audio = await GlobalServices.pinepodsService!.highlightAudio(_clip.id!);
      if (mounted) await shareNoteFile(audio, '$_fileName.mp3', 'audio/mpeg', origin);
    } on TimeoutException {
      if (mounted) setState(() => _problem = L.of(context)!.listening_notes_audio_timeout);
    } catch (e) {
      if (mounted) setState(() => _problem = '$e');
    } finally {
      if (mounted) setState(() => _cutting = false);
    }
  }

  Future<void> _shareVideo(BuildContext anchor) async {
    final origin = shareOrigin(anchor);
    final service = GlobalServices.pinepodsService!;
    final (shape, captions, failed) = (_shape, _captions, L.of(context)!.clips_video_failed);
    setState(() {
      _rendering = 0;
      _problem = null;
    });
    try {
      while (true) {
        final video = await service.makeClipVideo(_clip.id!, shape: shape, captions: captions);
        // Closing the sheet ends the waiting.
        if (!mounted) return;
        if (video.status == 'ready') break;
        if (video.status != 'rendering') return setState(() => _problem = failed);
        setState(() => _rendering = video.progress);
        await Future<void>.delayed(const Duration(seconds: 1));
        if (!mounted) return;
      }
      final file = await service.clipVideo(_clip.id!, shape: shape, captions: captions);
      if (mounted) await shareNoteFile(file, '$_fileName.mp4', 'video/mp4', origin);
    } catch (e) {
      if (mounted) setState(() => _problem = '$e');
    } finally {
      if (mounted) setState(() => _rendering = null);
    }
  }

  Widget _file({required IconData icon, required String name, required String note, Widget? action}) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 6),
      child: Row(
        children: [
          Icon(icon, color: theme.hintColor),
          const SizedBox(width: 14),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(name, style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.w600)),
                Text(note, style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
              ],
            ),
          ),
          if (action != null) action,
        ],
      ),
    );
  }

  Widget _spinner([int? percent]) => Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2)),
          if (percent != null) ...[const SizedBox(width: 8), Text('$percent%')],
        ],
      );

  List<Widget> _link(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final small = theme.textTheme.bodySmall!.copyWith(color: theme.hintColor);
    if (_clip.share?.isLive ?? false) {
      final until = _clip.share!.expiresAt;
      return [
        Container(
          padding: const EdgeInsets.fromLTRB(14, 4, 4, 4),
          decoration: BoxDecoration(color: softFill(theme), borderRadius: BorderRadius.circular(14)),
          child: Row(
            children: [
              Expanded(child: Text(_address, maxLines: 1, overflow: TextOverflow.ellipsis)),
              IconButton(icon: const Icon(PhosphorIconsRegular.copy, size: 20), tooltip: l.clips_copy, onPressed: _copy),
            ],
          ),
        ),
        const SizedBox(height: 6),
        Row(
          children: [
            Expanded(
              child: Text(
                until == null
                    ? l.clips_no_end
                    : l.clips_until(DateFormat.yMMMd(Localizations.localeOf(context).toString()).format(until)),
                style: small,
              ),
            ),
            TextButton(
              onPressed: _busy ? null : () => _change(() => _store.unshareClip(_clip)),
              child: Text(l.clips_remove_link),
            ),
          ],
        ),
        const SizedBox(height: 6),
        Builder(
          builder: (anchor) => FilledButton.icon(
            onPressed: () => _shareLink(anchor),
            icon: const Icon(PhosphorIconsRegular.shareNetwork, size: 18),
            label: Text(l.clips_share_link),
          ),
        ),
      ];
    }
    return [
      Text(l.clips_link_explained, style: theme.textTheme.bodyMedium),
      if (_clip.privateFeed)
        CheckboxListTile(
          contentPadding: EdgeInsets.zero,
          controlAffinity: ListTileControlAffinity.leading,
          value: _confirmed,
          onChanged: (value) => setState(() => _confirmed = value ?? false),
          title: Text(l.clips_private_feed),
          subtitle: Text(l.clips_private_feed_note),
        ),
      const SizedBox(height: 8),
      Row(
        children: [
          Expanded(child: Text(l.clips_lasts)),
          DropdownButton<int>(
            value: _days,
            underline: const SizedBox.shrink(),
            onChanged: (days) => setState(() => _days = days ?? _days),
            items: [
              for (final days in const [7, 30, 60]) DropdownMenuItem(value: days, child: Text(l.clips_days(days))),
              DropdownMenuItem(value: 365, child: Text(l.clips_a_year)),
              DropdownMenuItem(value: 0, child: Text(l.clips_no_end)),
            ],
          ),
        ],
      ),
      const SizedBox(height: 8),
      Builder(
        builder: (anchor) => FilledButton.icon(
          onPressed: _busy || (_clip.privateFeed && !_confirmed)
              ? null
              : () => _change(
                    () => _store.shareClip(_clip, days: _days == 0 ? null : _days, allowPrivate: _confirmed),
                    then: () => _shareLink(anchor),
                  ),
          icon: const Icon(PhosphorIconsRegular.link, size: 18),
          label: Text(l.clips_create_link),
        ),
      ),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final canVideo = (_clip.end ?? 0) - (_clip.start ?? 0) <= _maxVideoSeconds;
    return SingleChildScrollView(
      padding: const EdgeInsets.fromLTRB(20, 0, 20, 20),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(l.clips_share, style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold)),
          const SizedBox(height: 2),
          Text(clipTitle(_clip),
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
              style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor)),
          const SizedBox(height: 16),
          ..._link(context),
          const SizedBox(height: 12),
          const Divider(),
          _file(
            icon: PhosphorIconsRegular.musicNotes,
            name: l.clips_audio,
            note: 'MP3',
            action: _cutting
                ? _spinner()
                : Builder(builder: (anchor) => TextButton(onPressed: () => _shareAudio(anchor), child: Text(l.clips_save_file))),
          ),
          _file(
            icon: PhosphorIconsRegular.filmStrip,
            name: l.clips_video,
            note: canVideo ? l.clips_video_note : l.clips_video_limit(_maxVideoSeconds ~/ 60),
            action: !canVideo
                ? null
                : _rendering != null
                    ? _spinner(_rendering)
                    : Builder(builder: (anchor) => TextButton(onPressed: () => _shareVideo(anchor), child: Text(l.clips_save_file))),
          ),
          if (canVideo)
            Padding(
              padding: const EdgeInsets.only(left: 38, top: 4),
              child: Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  _pill(
                      label: l.clips_square, selected: _shape == 'square', onTap: () => setState(() => _shape = 'square')),
                  _pill(
                      label: l.clips_vertical, selected: _shape == 'vertical', onTap: () => setState(() => _shape = 'vertical')),
                  if (_choices.transcript)
                    _pill(
                      icon: PhosphorIconsRegular.closedCaptioning,
                      label: l.clips_captions,
                      selected: _captions == 'transcript',
                      onTap: () => setState(() => _captions = _captions == 'transcript' ? 'none' : 'transcript'),
                    ),
                  if (_choices.uploaded)
                    _pill(
                      icon: PhosphorIconsRegular.closedCaptioning,
                      label: l.clips_captions_uploaded,
                      selected: _captions == 'uploaded',
                      onTap: () => setState(() => _captions = _captions == 'uploaded' ? 'none' : 'uploaded'),
                    ),
                ],
              ),
            ),
          if (_problem != null)
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Text(_problem!, style: TextStyle(color: theme.colorScheme.error)),
            ),
        ],
      ),
    );
  }
}

/// A clip in the list of all clips: the artwork plays just the clip.
class ClipTile extends StatelessWidget {
  final ListeningNote clip;

  const ClipTile({super.key, required this.clip});

  Future<void> _delete(BuildContext context) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    if (!await confirmClipDelete(context, clip)) return;
    try {
      await _store.delete(clip);
    } catch (e) {
      noteSnack(messenger, L.current.listening_notes_not_saved('$e'), error: true);
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final small = theme.textTheme.bodySmall!.copyWith(color: theme.hintColor);
    final accent = readableAccent(theme, theme.scaffoldBackgroundColor);
    final start = clip.start ?? 0, end = clip.end ?? 0;
    final title = clipTitle(clip);
    final under = [if (title != clip.episodeTitle) clip.episodeTitle, clip.podcastName].whereType<String>().where((s) => s.isNotEmpty);
    return ListenableBuilder(
      listenable: ClipPreview.instance,
      builder: (context, _) {
        final at = ClipPreview.instance.positionOf(clip);
        return InkWell(
          onTap: clip.available ? () => showClipEditor(context, clip) : null,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 10, 4, 10),
            child: Row(
              children: [
                Semantics(
                  button: true,
                  label: '${at == null ? l.clips_play : l.clips_stop}: $title',
                  excludeSemantics: true,
                  child: GestureDetector(
                    onTap: clip.available ? () => _togglePreview(context, clip, start, end) : null,
                    child: Stack(
                      alignment: Alignment.center,
                      children: [
                        LazyNetworkImage(
                            imageUrl: clip.artwork ?? '', width: 64, height: 64, borderRadius: BorderRadius.circular(12)),
                        if (clip.available)
                          Container(
                            width: 34,
                            height: 34,
                            decoration: const BoxDecoration(color: Colors.black54, shape: BoxShape.circle),
                            child: Icon(at == null ? PhosphorIconsFill.play : PhosphorIconsFill.stop,
                                size: 16, color: Colors.white),
                          ),
                      ],
                    ),
                  ),
                ),
                const SizedBox(width: 14),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(title,
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.bold)),
                      Text(under.join(' · '), maxLines: 1, overflow: TextOverflow.ellipsis, style: small),
                      const SizedBox(height: 2),
                      if (at != null)
                        Padding(
                          padding: const EdgeInsets.symmetric(vertical: 6),
                          child: LinearProgressIndicator(
                            value: ((at - start) / (end - start)).clamp(0.0, 1.0),
                            minHeight: 4,
                            borderRadius: BorderRadius.circular(2),
                          ),
                        )
                      else
                        Row(
                          children: [
                            Flexible(
                              child: Text(
                                clip.available ? '${formatNoteTime(start)} – ${formatNoteTime(end)}' : l.listening_notes_gone,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: small.copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
                              ),
                            ),
                            if (clip.share?.isLive ?? false) ...[
                              const SizedBox(width: 10),
                              Icon(PhosphorIconsRegular.link, size: 13, color: accent),
                              const SizedBox(width: 4),
                              Flexible(
                                child: Text(l.clips_shared,
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: small.copyWith(color: accent)),
                              ),
                            ],
                          ],
                        ),
                    ],
                  ),
                ),
                if (clip.available || (clip.share?.isLive ?? false))
                  IconButton(
                    icon: const Icon(PhosphorIconsRegular.shareNetwork, size: 20),
                    tooltip: l.clips_share,
                    onPressed: () => showClipShare(context, clip),
                  ),
                PopupMenuButton<VoidCallback>(
                  tooltip: l.more_label,
                  icon: const Icon(PhosphorIconsRegular.dotsThreeVertical, size: 20),
                  onSelected: (action) => action(),
                  itemBuilder: (_) => [
                    if (clip.available)
                      PopupMenuItem(value: () => showClipEditor(context, clip), child: Text(l.clips_edit)),
                    PopupMenuItem(value: () => _delete(context), child: Text(l.clips_delete)),
                  ],
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}
