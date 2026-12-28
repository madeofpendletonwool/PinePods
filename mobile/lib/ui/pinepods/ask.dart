// lib/ui/pinepods/ask.dart
// Ask about the transcripts of one's podcasts, plus the summary and chapters on the episode page and
// "catch me up" on the podcast page. Everything here is wrapped in [AskOnly]: while the server has no
// language model to answer with, none of it exists.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';
import 'package:pinepods_mobile/services/ask/recap_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/notes/listening_notes_store.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/clips.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_details.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_nav.dart';
import 'package:pinepods_mobile/ui/widgets/lazy_network_image.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_picker_sheet.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:pinepods_mobile/ui/widgets/transcript_hit_card.dart';
import 'package:provider/provider.dart';

AskService get _ask => AskService.instance;

/// Shows [builder] while the feature exists, and nothing at all otherwise.
class AskOnly extends StatelessWidget {
  final Widget Function(BuildContext context, AskFeature feature) builder;

  const AskOnly({super.key, required this.builder});

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<AskFeature>(
        valueListenable: _ask.feature,
        builder: (context, feature, _) => feature.ready ? builder(context, feature) : const SizedBox.shrink(),
      );
}

/// A page of the feature: closes itself when the feature goes away, and keeps checking meanwhile.
class _AskPageGate extends StatefulWidget {
  final Widget child;

  const _AskPageGate({required this.child});

  @override
  State<_AskPageGate> createState() => _AskPageGateState();
}

class _AskPageGateState extends State<_AskPageGate> {
  Timer? _timer;

  @override
  void initState() {
    super.initState();
    _ask.feature.addListener(_check);
    unawaited(_ask.refresh());
    _timer = Timer.periodic(const Duration(seconds: 15), (_) => unawaited(_ask.refresh()));
    if (!_ask.feature.value.ready) WidgetsBinding.instance.addPostFrameCallback((_) => _check());
  }

  @override
  void dispose() {
    _timer?.cancel();
    _ask.feature.removeListener(_check);
    super.dispose();
  }

  void _check() {
    if (!mounted || _ask.feature.value.ready) return;
    final route = ModalRoute.of(context);
    // Whatever is open on top of it stays.
    if (route != null && route.isActive && !route.isFirst) Navigator.of(context).removeRoute(route);
  }

  @override
  Widget build(BuildContext context) => AskOnly(builder: (_, __) => widget.child);
}

void openAskPage(BuildContext context, {int? podcastId, int? episodeId, String? about, String? question}) {
  Navigator.push(
    context,
    MaterialPageRoute<void>(
      settings: const RouteSettings(name: 'ask'),
      builder: (_) => AskPage(podcastId: podcastId, episodeId: episodeId, about: about, question: question),
    ),
  );
}

String _failure(AppLocalizations l, String? code) => switch (code) {
      'unreachable' => l.ask_failed_unreachable,
      'refused' => l.ask_failed_refused,
      'timeout' => l.ask_failed_timeout,
      'stopped' || 'interrupted' => l.ask_failed_stopped,
      _ => l.ask_failed,
    };

String _stage(AppLocalizations l, String? stage) => switch (stage) {
      'waiting' => l.ask_stage_waiting,
      'searching' => l.ask_stage_searching,
      'writing' => l.ask_stage_writing,
      'checking' => l.ask_stage_checking,
      _ => l.ask_stage_reading,
    };

void _showError(BuildContext context, Object e) {
  if (!context.mounted || (e is AskException && e.gone)) return;
  final message = e is AskException ? e.message : null;
  ScaffoldMessenger.maybeOf(context)
      ?.showSnackBar(SnackBar(content: Text(message ?? L.of(context)!.ask_request_failed)));
}

Future<void> _playFrom(BuildContext context, AskEpisode episode, double seconds) async {
  final messenger = ScaffoldMessenger.maybeOf(context);
  final audio = GlobalServices.pinepodsAudioService;
  if (audio == null) return;
  try {
    await audio.playFrom(episode.toEpisode(), seconds);
  } catch (e) {
    messenger?.showSnackBar(SnackBar(content: Text(L.current.failed_to_play_episode('$e'))));
  }
}

class _Working extends StatelessWidget {
  final String? stage;
  final double progress;

  const _Working({this.stage, this.progress = 0});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Semantics(
      liveRegion: true,
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 10),
        child: Row(
          children: [
            SizedBox(
              width: 18,
              height: 18,
              child: CircularProgressIndicator(strokeWidth: 2, value: progress > 0 ? progress : null),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Text(_stage(L.of(context)!, stage),
                  style: theme.textTheme.bodyMedium!.copyWith(color: theme.hintColor)),
            ),
          ],
        ),
      ),
    );
  }
}

class _Fine extends StatelessWidget {
  final String text;

  const _Fine(this.text);

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Text(text, style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor, height: 1.4)),
    );
  }
}

/// Said wherever something can be asked while the model runs elsewhere.
class AskRemoteNotice extends StatelessWidget {
  /// What is sent, when it isn't a question.
  final String? text;

  const AskRemoteNotice({super.key, this.text});

  @override
  Widget build(BuildContext context) => AskOnly(
        builder: (context, feature) => feature.remote
            ? Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Padding(
                    padding: const EdgeInsets.only(top: 9, right: 8),
                    child: Icon(PhosphorIconsRegular.cloudArrowUp, size: 16, color: Theme.of(context).hintColor),
                  ),
                  Expanded(child: _Fine(text ?? L.of(context)!.ask_remote_notice)),
                ],
              )
            : const SizedBox.shrink(),
      );
}

/// A line of text with the time it was said at.
class _Moment extends StatelessWidget {
  final String text;
  final double? start;
  final void Function(double seconds)? onPlay;
  final List<Widget> actions;

  const _Moment({required this.text, required this.start, required this.onPlay, this.actions = const []});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final at = start, play = onPlay;
    return Padding(
      padding: const EdgeInsets.only(top: 10),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (at != null && play != null)
            MomentButton(label: formatTranscriptTime(at), accent: theme.colorScheme.primary, onTap: () => play(at))
          else
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Icon(PhosphorIconsRegular.quotes, size: 16, color: theme.hintColor),
            ),
          const SizedBox(width: 10),
          Expanded(child: Text(text, style: theme.textTheme.bodyMedium!.copyWith(height: 1.4))),
          ...actions,
        ],
      ),
    );
  }
}

/// An episode in a list of what was found: opens it, or its podcast.
class AskEpisodeHead extends StatelessWidget {
  final AskEpisode episode;

  const AskEpisodeHead(this.episode, {super.key});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final date = DateTime.tryParse(episode.published);
    final locale = Localizations.localeOf(context).toString();
    final small = theme.textTheme.bodySmall!.copyWith(color: theme.hintColor);
    return InkWell(
      borderRadius: BorderRadius.circular(10),
      onTap: () => Navigator.push(
        context,
        MaterialPageRoute<void>(builder: (_) => PinepodsEpisodeDetails(initialEpisode: episode.toEpisode())),
      ),
      child: Row(
        children: [
          LazyNetworkImage(imageUrl: episode.artwork, width: 44, height: 44, borderRadius: BorderRadius.circular(8)),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(episode.title,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.w600)),
                Row(
                  children: [
                    Flexible(
                      child: InkWell(
                        borderRadius: BorderRadius.circular(6),
                        onTap: () => navigateToPodcastById(context, episode.podcastId,
                            fallbackTitle: episode.podcast, fallbackArtwork: episode.artwork),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(vertical: 5),
                          child: Text(episode.podcast, maxLines: 1, overflow: TextOverflow.ellipsis, style: small),
                        ),
                      ),
                    ),
                    if (date != null) Text(' · ${DateFormat.yMMMd(locale).format(date)}', style: small),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _Card extends StatelessWidget {
  final List<Widget> children;

  const _Card({required this.children});

  @override
  Widget build(BuildContext context) => Container(
        margin: const EdgeInsets.only(top: 10),
        padding: const EdgeInsets.all(14),
        decoration: BoxDecoration(color: softFill(Theme.of(context)), borderRadius: BorderRadius.circular(16)),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: children),
      );
}

/// One episode of an answer with what was said in it, to play, clip or write a note on.
class _SourceCard extends StatefulWidget {
  final AskEpisode episode;
  final List<AskSource> sources;

  const _SourceCard({super.key, required this.episode, required this.sources});

  @override
  State<_SourceCard> createState() => _SourceCardState();
}

class _SourceCardState extends State<_SourceCard> {
  ListeningNotesStore get _notes => ListeningNotesStore.instance;
  late final _target = NoteTarget.episode(widget.episode.id);

  @override
  void initState() {
    super.initState();
    unawaited(_notes.load(_target));
  }

  ListeningNote _draft(AskSource s) => ListeningNote(
        clientId: ListeningNotesStore.newClientId(),
        item: _target.item,
        episodeId: _target.id,
        podcastId: widget.episode.podcastId,
        start: s.stretch?.$1,
        end: s.stretch?.$2,
        // Without times there is no telling later which words were meant.
        text: s.start == null ? '“${s.text}”\n\n' : '',
        episodeTitle: widget.episode.title,
        podcastName: widget.episode.podcast,
        artwork: widget.episode.artwork,
      );

  Widget _action(IconData icon, String label, {required bool on, required VoidCallback onPressed}) {
    final theme = Theme.of(context);
    return IconButton(
      tooltip: label,
      visualDensity: VisualDensity.compact,
      icon: Icon(icon, size: 19, color: on ? theme.colorScheme.primary : theme.hintColor),
      onPressed: onPressed,
    );
  }

  List<Widget> _actions(AskSource s, List<ListeningNote> notes) {
    final l = L.of(context)!;
    final clip = s.keptIn(notes, clip: true), note = s.keptIn(notes, clip: false);
    return [
      if (s.start != null && _notes.clips)
        _action(PhosphorIconsRegular.scissors, clip == null ? l.clips_make : l.clips_edit,
            on: clip != null,
            onPressed: () => clip == null ? saveClip(context, _draft(s)) : showClipEditor(context, clip)),
      _action(PhosphorIconsRegular.notePencil, note == null ? l.listening_notes_add : l.listening_notes_edit,
          on: note != null,
          onPressed: () => showNoteEditor(context, note ?? _draft(s),
              mode: note == null ? NoteEditorMode.create : NoteEditorMode.edit)),
    ];
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
        listenable: _notes,
        builder: (context, _) {
          final notes = _notes.on(_target);
          return _Card(children: [
            AskEpisodeHead(widget.episode),
            for (final s in widget.sources)
              _Moment(
                text: s.text,
                start: s.start,
                onPlay: (t) => _playFrom(this.context, widget.episode, t),
                actions: _notes.unsupported ? const [] : _actions(s, notes),
              ),
          ]);
        },
      );
}

class _AnswerView extends StatelessWidget {
  final AskQuestion question;

  const _AnswerView(this.question);

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final answer = question.answer;
    return Padding(
      padding: const EdgeInsets.only(bottom: 28),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(question.question, style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.w700)),
          const SizedBox(height: 8),
          if (question.running) ...[
            _Working(stage: question.stage),
            if (question.soFar case final AskAnswer soFar)
              ..._found(context, soFar, soFar.claims.isEmpty ? l.ask_matches : l.ask_sources),
          ] else if (question.status == 'failed')
            Text(_failure(l, question.error))
          else if (answer != null && answer.claims.isEmpty)
            _Card(children: [
              Text(answer.nothing == 'no_transcripts' ? l.ask_no_transcripts : l.ask_nothing_found,
                  style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.w600)),
              _Fine(answer.nothing == 'no_transcripts' ? l.ask_no_transcripts_hint : l.ask_searched(answer.searched)),
            ])
          else if (answer != null)
            ..._found(context, answer, l.ask_sources),
        ],
      ),
    );
  }

  /// The claims, and below [title] the moments they rest on.
  List<Widget> _found(BuildContext context, AskAnswer answer, String title) {
    final theme = Theme.of(context);
    return [
      for (final claim in answer.claims) _claim(context, answer, claim),
      Padding(
        padding: const EdgeInsets.only(top: 12),
        child: Text(title,
            style: theme.textTheme.labelLarge!.copyWith(color: theme.hintColor, fontWeight: FontWeight.w600)),
      ),
      for (final MapEntry(key: id, value: sources) in answer.byEpisode.entries)
        if (answer.episodes[id] case final AskEpisode episode)
          _SourceCard(key: ValueKey(id), episode: episode, sources: sources)
        else
          _Fine(L.of(context)!.ask_source_gone),
    ];
  }

  Widget _claim(BuildContext context, AskAnswer answer, AskClaim claim) {
    final theme = Theme.of(context);
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SelectableText(claim.text, style: theme.textTheme.bodyLarge!.copyWith(height: 1.5)),
          const SizedBox(height: 6),
          Wrap(
            spacing: 6,
            runSpacing: 6,
            children: [
              for (final n in claim.sources)
                if (n >= 1 && n <= answer.sources.length)
                  if ((answer.sources[n - 1].start, answer.episodes[answer.sources[n - 1].episodeId])
                      case (final double start, final AskEpisode episode))
                    MomentButton(
                      label: formatTranscriptTime(start),
                      accent: theme.colorScheme.primary,
                      onTap: () => _playFrom(context, episode, start),
                    ),
            ],
          ),
        ],
      ),
    );
  }
}

/// Ask a question, follow it up, and look back at earlier ones.
class AskPage extends StatelessWidget {
  final int? podcastId;
  final int? episodeId;

  /// Name of the podcast or episode.
  final String? about;

  /// Asked right away.
  final String? question;

  const AskPage({super.key, this.podcastId, this.episodeId, this.about, this.question});

  @override
  Widget build(BuildContext context) =>
      _AskPageGate(child: _AskView(podcastId: podcastId, episodeId: episodeId, about: about, question: question));
}

class _AskView extends StatefulWidget {
  final int? podcastId, episodeId;
  final String? about, question;

  const _AskView({this.podcastId, this.episodeId, this.about, this.question});

  @override
  State<_AskView> createState() => _AskViewState();
}

class _AskViewState extends State<_AskView> {
  final _text = TextEditingController();
  final _scroll = ScrollController();
  late int? _podcastId = widget.podcastId;
  late int? _episodeId = widget.episodeId;
  late String? _about = widget.about;
  List<AskQuestion> _turns = const [];
  List<AskThread>? _threads;
  int? _threadId;
  bool _sending = false;
  bool _loading = false;
  Timer? _poll;

  bool get _talking => _threadId != null;
  bool get _busy => _sending || _turns.any((q) => q.running);

  @override
  void initState() {
    super.initState();
    _text.addListener(() => setState(() {}));
    if (widget.question case final String question) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _send(question));
    }
    unawaited(_loadThreads());
  }

  @override
  void dispose() {
    _poll?.cancel();
    _text.dispose();
    _scroll.dispose();
    super.dispose();
  }

  Future<void> _loadThreads() async {
    try {
      final threads = await _ask.threads();
      if (mounted) setState(() => _threads = threads);
    } catch (_) {
      if (mounted) setState(() => _threads ??= const []);
    }
  }

  Future<void> _open(AskThread thread) async {
    setState(() {
      _threadId = thread.id;
      _about = thread.about;
      _loading = true;
    });
    try {
      final turns = await _ask.thread(thread.id);
      if (!mounted || _threadId != thread.id) return;
      setState(() {
        _turns = turns;
        _podcastId = turns.last.podcastId;
        _episodeId = turns.last.episodeId;
        _loading = false;
      });
      _follow();
    } catch (e) {
      if (!mounted) return;
      _startOver();
      _showError(context, e);
    }
  }

  void _startOver() {
    _poll?.cancel();
    setState(() {
      _threadId = null;
      _turns = const [];
      _loading = false;
      _podcastId = widget.podcastId;
      _episodeId = widget.episodeId;
      _about = widget.about;
    });
    unawaited(_loadThreads());
  }

  Future<void> _send([String? typed]) async {
    final question = (typed ?? _text.text).trim();
    if (question.isEmpty || _busy) return;
    FocusScope.of(context).unfocus();
    setState(() => _sending = true);
    try {
      final started =
          await _ask.ask(question, podcastId: _podcastId, episodeId: _episodeId, threadId: _threadId);
      if (!mounted) return;
      _text.clear();
      setState(() {
        _threadId = started.threadId;
        _turns = [..._turns, started];
      });
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (_scroll.hasClients) {
          _scroll.animateTo(_scroll.position.maxScrollExtent,
              duration: const Duration(milliseconds: 300), curve: Curves.easeOut);
        }
      });
      _follow();
    } catch (e) {
      if (!mounted) return;
      if (_text.text.isEmpty) _text.text = question;
      _showError(context, e);
    } finally {
      if (mounted) setState(() => _sending = false);
    }
  }

  /// Look after the running question until it's done.
  void _follow() {
    _poll?.cancel();
    final running = _turns.where((q) => q.running).firstOrNull;
    if (running == null) return;
    _poll = Timer(const Duration(milliseconds: 800), () async {
      List<AskQuestion>? next;
      try {
        final now = await _ask.question(running.id);
        next = [for (final q in _turns) q.id == now.id ? now : q];
      } on AskException catch (e) {
        if (e.notFound) next = [for (final q in _turns) if (q.id != running.id) q];
      }
      if (!mounted || _threadId != running.threadId) return;
      if (next != null) setState(() => _turns = next!);
      _follow();
    });
  }

  Future<void> _delete([AskThread? thread, bool all = false]) async {
    final l = L.of(context)!;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(all ? l.ask_delete_all_title : l.ask_delete_title),
        content: Text(l.ask_delete_message),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
          TextButton(onPressed: () => Navigator.pop(context, true), child: Text(l.ask_delete)),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    try {
      await _ask.deleteThreads(all ? null : thread?.id ?? _threadId);
      if (mounted) _startOver();
    } catch (e) {
      if (mounted) _showError(context, e);
    }
  }

  Future<void> _pickPodcast() async {
    final service = GlobalServices.pinepodsService;
    final userId = GlobalServices.offlineActionQueue?.settingsService.pinepodsUserId;
    if (service == null || userId == null) return;
    final podcasts = service.getUserPodcasts(userId).then((all) => all
        // Videos have no transcripts to ask about.
        .where((p) => !p.url.contains('youtube.com'))
        .toList()
      ..sort((a, b) => a.title.toLowerCase().compareTo(b.title.toLowerCase())));
    final picked = await showPodcastPicker(context, podcasts: podcasts, selected: _podcastId);
    if (picked == null || !mounted) return;
    setState(() {
      _podcastId = picked.podcast?.id;
      _about = picked.podcast?.title;
    });
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return Scaffold(
      appBar: AppBar(
        title: Text(l.ask_title),
        actions: [
          if (_talking) ...[
            IconButton(onPressed: _delete, tooltip: l.ask_delete, icon: const Icon(PhosphorIconsRegular.trash)),
            IconButton(
                onPressed: _startOver, tooltip: l.ask_new_question, icon: const Icon(PhosphorIconsRegular.plus)),
          ],
        ],
      ),
      body: SafeArea(
        child: Column(
          children: [
            Expanded(
              child: ListView(
                controller: _scroll,
                keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
                padding: const EdgeInsets.fromLTRB(20, 12, 20, 24),
                children: _talking ? _conversation(l) : _start(l),
              ),
            ),
            _input(l),
          ],
        ),
      ),
    );
  }

  List<Widget> _conversation(AppLocalizations l) => [
        if (_loading) const Padding(padding: EdgeInsets.all(32), child: Center(child: CircularProgressIndicator())),
        for (final q in _turns) _AnswerView(q),
        if (_turns.any((q) => q.answer?.claims.isNotEmpty ?? false)) _Fine(l.ask_check),
      ];

  List<Widget> _start(AppLocalizations l) {
    final theme = Theme.of(context);
    final threads = _threads;
    return [
      Text(l.ask_subtitle, style: theme.textTheme.bodyLarge!.copyWith(color: theme.hintColor, height: 1.45)),
      const AskRemoteNotice(),
      const SizedBox(height: 24),
      if (threads != null && threads.isEmpty)
        for (final example in [l.ask_example_1, l.ask_example_2, l.ask_example_3])
          Padding(
            padding: const EdgeInsets.only(bottom: 10),
            child: Material(
              color: softFill(theme),
              borderRadius: BorderRadius.circular(14),
              child: InkWell(
                borderRadius: BorderRadius.circular(14),
                onTap: () => _text.text = example,
                child: Padding(
                  padding: const EdgeInsets.all(14),
                  child: Row(children: [
                    Icon(PhosphorIconsRegular.quotes, size: 18, color: theme.hintColor),
                    const SizedBox(width: 12),
                    Expanded(child: Text(example, style: theme.textTheme.bodyMedium)),
                  ]),
                ),
              ),
            ),
          ),
      if (threads != null && threads.isNotEmpty) ...[
        Row(
          children: [
            Expanded(
              child: Text(l.ask_earlier, style: theme.textTheme.titleMedium!.copyWith(fontWeight: FontWeight.bold)),
            ),
            TextButton(onPressed: () => _delete(null, true), child: Text(l.ask_delete_all)),
          ],
        ),
        for (final t in threads)
          ListTile(
            contentPadding: EdgeInsets.zero,
            title: Text(t.question, maxLines: 2, overflow: TextOverflow.ellipsis),
            subtitle: t.about == null && t.questions < 2
                ? null
                : Text([if (t.about != null) t.about!, if (t.questions > 1) l.ask_follow_ups(t.questions - 1)].join(' · '),
                    maxLines: 1, overflow: TextOverflow.ellipsis),
            trailing: IconButton(
              tooltip: l.ask_delete,
              icon: const Icon(PhosphorIconsRegular.trash, size: 18),
              onPressed: () => _delete(t),
            ),
            onTap: () => _open(t),
          ),
        _Fine(l.ask_history_private),
      ],
    ];
  }

  Widget _input(AppLocalizations l) {
    final theme = Theme.of(context);
    final canPick = !_talking && widget.episodeId == null && widget.podcastId == null;
    final canSend = !_busy && _text.text.trim().isNotEmpty;
    final scope = Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        Icon(
          _episodeId != null
              ? PhosphorIconsRegular.waveform
              : _podcastId != null
                  ? PhosphorIconsRegular.microphoneStage
                  : PhosphorIconsRegular.books,
          size: 16,
          color: theme.hintColor,
        ),
        const SizedBox(width: 6),
        Flexible(
          child: Text(
            (_podcastId ?? _episodeId) == null ? l.ask_all_podcasts : _about ?? '',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor),
          ),
        ),
        if (canPick) Icon(PhosphorIconsRegular.caretDown, size: 12, color: theme.hintColor),
      ],
    );
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 10),
      child: Container(
        decoration: BoxDecoration(color: softFill(theme), borderRadius: BorderRadius.circular(22)),
        padding: const EdgeInsets.fromLTRB(16, 4, 8, 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            TextField(
              controller: _text,
              minLines: 1,
              maxLines: 4,
              maxLength: 500,
              textCapitalization: TextCapitalization.sentences,
              textInputAction: TextInputAction.send,
              onSubmitted: (_) => _send(),
              buildCounter: (context, {required currentLength, required isFocused, maxLength}) => null,
              decoration: InputDecoration(
                hintText: _talking ? l.ask_follow_up : l.ask_placeholder,
                border: InputBorder.none,
                enabledBorder: InputBorder.none,
                focusedBorder: InputBorder.none,
                filled: false,
                contentPadding: const EdgeInsets.symmetric(vertical: 10),
              ),
            ),
            Row(
              children: [
                Expanded(
                  child: Align(
                    alignment: Alignment.centerLeft,
                    child: canPick
                        ? Semantics(
                            button: true,
                            child: InkWell(
                              borderRadius: BorderRadius.circular(12),
                              onTap: _pickPodcast,
                              child: Padding(padding: const EdgeInsets.symmetric(vertical: 8), child: scope),
                            ),
                          )
                        : scope,
                  ),
                ),
                IconButton.filled(
                  onPressed: canSend ? _send : null,
                  tooltip: l.ask_send,
                  icon: _busy
                      ? const SizedBox(width: 18, height: 18, child: CircularProgressIndicator(strokeWidth: 2))
                      : const Icon(PhosphorIconsRegular.arrowUp, size: 20),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}

/// On the search page: ask what was typed instead of looking for the words.
class AskSearchEntry extends StatelessWidget {
  final String query;

  const AskSearchEntry({super.key, this.query = ''});

  @override
  Widget build(BuildContext context) => AskOnly(
        builder: (context, _) {
          final l = L.of(context)!;
          final theme = Theme.of(context);
          final question = query.trim();
          return Padding(
            padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
            child: Material(
              color: softFill(theme),
              borderRadius: BorderRadius.circular(16),
              child: ListTile(
                shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
                leading: const Icon(PhosphorIconsRegular.chatsCircle),
                title: Text(l.ask_title, style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.w600)),
                subtitle: Text(question.isEmpty ? l.ask_search_hint : '“$question”',
                    maxLines: 1, overflow: TextOverflow.ellipsis),
                trailing: const Icon(PhosphorIconsRegular.arrowRight, size: 18),
                onTap: () => openAskPage(context, question: question.isEmpty ? null : question),
              ),
            ),
          );
        },
      );
}

List<Widget> _summaryBody(BuildContext context, EpisodeSummary s, void Function(double) onPlay) {
  final l = L.of(context)!;
  final theme = Theme.of(context);
  return switch (s.status) {
    'ready' => [
        const SizedBox(height: 10),
        SelectableText(s.summary ?? '', style: theme.textTheme.bodyMedium!.copyWith(height: 1.5)),
        for (final p in s.points) _Moment(text: p.text, start: p.start, onPlay: onPlay),
      ],
    'running' => [_Working(stage: s.stage, progress: s.progress)],
    'failed' => [_Fine(_failure(l, s.error))],
    'no_transcript' => [_Fine(l.ask_no_transcript)],
    _ => const [],
  };
}

/// On the episode page: its summary, or a way to get one, and a way to ask about it. Only for
/// episodes with a transcript.
class EpisodeSummarySection extends StatefulWidget {
  final int episodeId;
  final String title;
  final void Function(double seconds) onPlayFrom;

  const EpisodeSummarySection({super.key, required this.episodeId, required this.title, required this.onPlayFrom});

  @override
  State<EpisodeSummarySection> createState() => _EpisodeSummarySectionState();
}

class _EpisodeSummarySectionState extends State<EpisodeSummarySection> {
  EpisodeSummary? _summary;
  Timer? _poll;

  @override
  void initState() {
    super.initState();
    _ask.feature.addListener(_load);
    unawaited(_ask.refresh());
    unawaited(_load());
  }

  @override
  void didUpdateWidget(EpisodeSummarySection old) {
    super.didUpdateWidget(old);
    if (old.episodeId != widget.episodeId) {
      _summary = null;
      unawaited(_load());
    }
  }

  @override
  void dispose() {
    _poll?.cancel();
    _ask.feature.removeListener(_load);
    super.dispose();
  }

  Future<void> _load() async {
    _poll?.cancel();
    if (!_ask.feature.value.ready) return;
    final id = widget.episodeId;
    try {
      final summary = await _ask.summary(id);
      if (!mounted || id != widget.episodeId) return;
      setState(() => _summary = summary);
    } catch (_) {
      if (!mounted) return;
    }
    _again();
  }

  void _again() {
    _poll?.cancel();
    if (_summary?.running ?? false) _poll = Timer(const Duration(seconds: 2), _load);
  }

  Future<void> _start() async {
    try {
      final summary = await _ask.summarise(widget.episodeId);
      if (!mounted) return;
      setState(() => _summary = summary);
      _again();
    } catch (e) {
      if (mounted) _showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) => AskOnly(
        builder: (context, _) {
          final s = _summary;
          if (s == null || s.status == 'no_transcript') return const SizedBox.shrink();
          final l = L.of(context)!;
          final theme = Theme.of(context);
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const SizedBox(height: 20),
              Text(l.ask_summary, style: theme.textTheme.titleMedium!.copyWith(fontWeight: FontWeight.bold)),
              ..._summaryBody(context, s, widget.onPlayFrom),
              if (s.status == 'none') ...[_Fine(l.ask_summary_hint), const AskRemoteNotice()],
              if (s.status == 'ready') _Fine(s.source == 'upload' ? l.ask_summary_yours : l.ask_summary_note),
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  if (s.status == 'none' || s.status == 'failed')
                    OutlinedButton.icon(
                      onPressed: _start,
                      icon: const Icon(PhosphorIconsRegular.textAlignLeft, size: 18),
                      label: Text(s.status == 'failed' ? l.ask_try_again : l.ask_summarise),
                    ),
                  OutlinedButton.icon(
                    onPressed: () => openAskPage(context, episodeId: widget.episodeId, about: widget.title),
                    icon: const Icon(PhosphorIconsRegular.chatsCircle, size: 18),
                    label: Text(l.ask_episode),
                  ),
                ],
              ),
            ],
          );
        },
      );
}

/// On the episode page: chapters made from the transcript, or a way to get them. Only for episodes
/// with a transcript and without chapters of their own.
class EpisodeChaptersSection extends StatefulWidget {
  final int episodeId;
  final void Function(double seconds) onPlayFrom;

  /// New ones were made; the player may be playing the episode.
  final VoidCallback onMade;

  const EpisodeChaptersSection({super.key, required this.episodeId, required this.onPlayFrom, required this.onMade});

  @override
  State<EpisodeChaptersSection> createState() => _EpisodeChaptersSectionState();
}

class _EpisodeChaptersSectionState extends State<EpisodeChaptersSection> {
  EpisodeChapters? _chapters;
  Timer? _poll;

  @override
  void initState() {
    super.initState();
    _ask.feature.addListener(_load);
    unawaited(_load());
  }

  @override
  void didUpdateWidget(EpisodeChaptersSection old) {
    super.didUpdateWidget(old);
    if (old.episodeId != widget.episodeId) {
      _chapters = null;
      unawaited(_load());
    }
  }

  @override
  void dispose() {
    _poll?.cancel();
    _ask.feature.removeListener(_load);
    super.dispose();
  }

  Future<void> _load() async {
    _poll?.cancel();
    if (!_ask.feature.value.ready) return;
    final id = widget.episodeId;
    try {
      _show(id, await _ask.chapters(id));
    } catch (_) {
      if (mounted) _again();
    }
  }

  void _show(int id, EpisodeChapters chapters) {
    if (!mounted || id != widget.episodeId) return;
    final made = (_chapters?.running ?? false) && chapters.status == 'ready';
    setState(() => _chapters = chapters);
    if (made) widget.onMade();
    _again();
  }

  void _again() {
    _poll?.cancel();
    if (_chapters?.running ?? false) _poll = Timer(const Duration(seconds: 2), _load);
  }

  Future<void> _make({bool again = false}) async {
    final id = widget.episodeId;
    try {
      _show(id, await _ask.makeChapters(id, again: again));
    } catch (e) {
      if (mounted) _showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) => AskOnly(
        builder: (context, _) {
          final c = _chapters;
          if (c == null || c.hasOwn || c.status == 'no_transcript') return const SizedBox.shrink();
          final l = L.of(context)!;
          final theme = Theme.of(context);
          final ready = c.status == 'ready';
          return Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const SizedBox(height: 20),
              Text(l.chapters_label, style: theme.textTheme.titleMedium!.copyWith(fontWeight: FontWeight.bold)),
              for (final chapter in c.chapters)
                _Moment(text: chapter.title, start: chapter.start, onPlay: widget.onPlayFrom),
              if (c.running) _Working(stage: c.stage, progress: c.progress),
              if (c.status == 'failed') _Fine(_failure(l, c.error)),
              if (c.status == 'none') ...[_Fine(l.ask_chapters_hint), const AskRemoteNotice()],
              if (ready) _Fine(l.ask_chapters_note),
              if (!c.running) ...[
                const SizedBox(height: 10),
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: OutlinedButton.icon(
                    onPressed: () => _make(again: ready),
                    icon: const Icon(PhosphorIconsRegular.listNumbers, size: 18),
                    label: Text(switch (c.status) {
                      'ready' => l.ask_chapters_again,
                      'failed' => l.ask_try_again,
                      _ => l.ask_make_chapters,
                    }),
                  ),
                ),
              ],
            ],
          );
        },
      );
}

/// On the podcast page: catch up on unplayed episodes, or ask about the podcast.
class PodcastAskActions extends StatefulWidget {
  final int podcastId;
  final String title;

  const PodcastAskActions({super.key, required this.podcastId, required this.title});

  @override
  State<PodcastAskActions> createState() => _PodcastAskActionsState();
}

class _PodcastAskActionsState extends State<PodcastAskActions> {
  @override
  void initState() {
    super.initState();
    unawaited(_ask.refresh());
  }

  @override
  Widget build(BuildContext context) => AskOnly(
        builder: (context, _) {
          final l = L.of(context)!;
          return Padding(
            padding: const EdgeInsets.only(top: 16),
            child: Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                OutlinedButton.icon(
                  onPressed: () => Navigator.push(
                    context,
                    MaterialPageRoute<void>(
                      settings: const RouteSettings(name: 'catch_up'),
                      builder: (_) => CatchUpPage(podcastId: widget.podcastId, title: widget.title),
                    ),
                  ),
                  icon: const Icon(PhosphorIconsRegular.fastForward, size: 18),
                  label: Text(l.ask_catch_up),
                ),
                OutlinedButton.icon(
                  onPressed: () => openAskPage(context, podcastId: widget.podcastId, about: widget.title),
                  icon: const Icon(PhosphorIconsRegular.chatsCircle, size: 18),
                  label: Text(l.ask_podcast),
                ),
              ],
            ),
          );
        },
      );
}

/// The newest unplayed episodes of a podcast, in short.
class CatchUpPage extends StatelessWidget {
  final int podcastId;
  final String title;

  const CatchUpPage({super.key, required this.podcastId, required this.title});

  @override
  Widget build(BuildContext context) => _AskPageGate(child: _CatchUpView(podcastId: podcastId, title: title));
}

class _CatchUpView extends StatefulWidget {
  final int podcastId;
  final String title;

  const _CatchUpView({required this.podcastId, required this.title});

  @override
  State<_CatchUpView> createState() => _CatchUpViewState();
}

class _CatchUpViewState extends State<_CatchUpView> {
  List<CatchUpEpisode>? _episodes;
  bool _failed = false;
  bool _starting = false;
  Timer? _poll;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  void _show(List<CatchUpEpisode> episodes) {
    if (!mounted) return;
    setState(() {
      _episodes = episodes;
      _failed = false;
    });
    _poll?.cancel();
    if (episodes.any((e) => e.summary.running)) _poll = Timer(const Duration(seconds: 2), _load);
  }

  Future<void> _load() async {
    try {
      _show(await _ask.catchUp(widget.podcastId));
    } catch (_) {
      if (!mounted) return;
      if (_episodes == null) {
        setState(() => _failed = true);
      } else {
        _poll = Timer(const Duration(seconds: 5), _load);
      }
    }
  }

  Future<void> _start() async {
    setState(() => _starting = true);
    try {
      _show(await _ask.startCatchUp(widget.podcastId));
    } catch (e) {
      if (mounted) _showError(context, e);
    } finally {
      if (mounted) setState(() => _starting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final episodes = _episodes;
    final missing = episodes?.where((e) => e.summary.status == 'none' || e.summary.status == 'failed').length ?? 0;
    final running = episodes?.any((e) => e.summary.running) ?? false;
    return Scaffold(
      appBar: AppBar(title: Text(l.ask_catch_up)),
      body: SafeArea(
        child: ListView(
          padding: const EdgeInsets.fromLTRB(20, 8, 20, 24),
          children: [
            Text(widget.title, style: theme.textTheme.titleMedium!.copyWith(fontWeight: FontWeight.bold)),
            _Fine(l.ask_catch_up_hint),
            if (episodes == null && !_failed)
              const Padding(padding: EdgeInsets.all(32), child: Center(child: CircularProgressIndicator())),
            if (_failed)
              SoftEmptyState(
                icon: PhosphorIconsRegular.warningCircle,
                title: l.ask_request_failed,
                action: OutlinedButton(onPressed: _load, child: Text(l.ask_try_again)),
              ),
            if (episodes != null && episodes.isEmpty)
              SoftEmptyState(icon: PhosphorIconsRegular.checkCircle, title: l.ask_all_caught_up),
            if (missing > 0 && !running) ...[
              const AskRemoteNotice(),
              const SizedBox(height: 12),
              FilledButton.icon(
                onPressed: _starting ? null : _start,
                icon: const Icon(PhosphorIconsRegular.textAlignLeft, size: 18),
                label: Text(l.ask_summarise_episodes(missing)),
              ),
              const SizedBox(height: 6),
            ],
            for (final e in episodes ?? const <CatchUpEpisode>[])
              _Card(children: [
                AskEpisodeHead(e.episode),
                ..._summaryBody(context, e.summary, (t) => _playFrom(context, e.episode, t)),
              ]),
          ],
        ),
      ),
    );
  }
}

/// "Where was I?", by the player: offers a recap of what was heard before a break, then shows it.
/// Takes no room while there's nothing to offer.
class RecapCard extends StatelessWidget {
  const RecapCard({super.key});

  RecapService get _recaps => RecapService.instance;

  Future<void> _make(BuildContext context) async {
    try {
      await _recaps.make();
    } catch (e) {
      if (context.mounted) _showError(context, e);
    }
  }

  Future<void> _turnOff(BuildContext context) async {
    final messenger = ScaffoldMessenger.maybeOf(context);
    final done = L.of(context)!.recap_turned_off;
    try {
      await _ask.setRecapSettings(mode: 'off');
      _recaps.dismiss();
      messenger?.showSnackBar(SnackBar(content: Text(done)));
    } catch (e) {
      if (context.mounted) _showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) => AskOnly(
        builder: (context, _) => ValueListenableBuilder<RecapOffer?>(
          valueListenable: _recaps.offer,
          builder: (context, offer, _) => offer == null ? const SizedBox.shrink() : _card(context, offer),
        ),
      );

  Widget _card(BuildContext context, RecapOffer offer) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final recap = offer.recap;
    final leftAt = formatTranscriptTime(offer.position.toDouble());
    void seek(double seconds) => Provider.of<AudioBloc>(context, listen: false).transitionPosition(seconds);
    final text = theme.textTheme.bodyMedium!.copyWith(height: 1.45);
    Widget paragraph(InlineSpan span, [Color? color]) => Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text.rich(span, style: text.copyWith(color: color)),
        );
    final List<Widget> body;
    if (recap != null && recap.running) {
      body = [_Working(stage: recap.stage)];
    } else if (recap != null && recap.status == 'ready') {
      body = [
        if (recap.earlier case final String earlier) paragraph(TextSpan(text: earlier), theme.hintColor),
        paragraph(TextSpan(children: [
          TextSpan(text: '${l.recap_recent} ', style: const TextStyle(fontWeight: FontWeight.w600)),
          TextSpan(text: recap.recent ?? ''),
        ])),
        for (final m in recap.moments) _Moment(text: m.text, start: m.start, onPlay: seek),
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: TextButton(onPressed: () => seek(offer.position.toDouble()), child: Text(l.recap_back(leftAt))),
        ),
        _Fine(l.recap_note(leftAt)),
      ];
    } else {
      body = [
        paragraph(TextSpan(text: recap == null ? '${l.recap_days(offer.days)} ${l.recap_offer}' : _failure(l, recap.error))),
        AskRemoteNotice(text: l.recap_remote_notice),
        const SizedBox(height: 10),
        Align(
          alignment: AlignmentDirectional.centerStart,
          child: FilledButton.tonalIcon(
            onPressed: () => _make(context),
            icon: const Icon(PhosphorIconsRegular.clockCounterClockwise, size: 18),
            label: Text(recap == null ? l.recap_make : l.ask_try_again),
          ),
        ),
      ];
    }
    return Semantics(
      container: true,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.45),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(10, 0, 10, 8),
          child: Material(
            color: theme.colorScheme.surface,
            elevation: 4,
            clipBehavior: Clip.antiAlias,
            borderRadius: BorderRadius.circular(16),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  children: [
                    const SizedBox(width: 16),
                    const Icon(PhosphorIconsRegular.clockCounterClockwise, size: 18),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(l.recap_title,
                          style: theme.textTheme.titleSmall!.copyWith(fontWeight: FontWeight.w600)),
                    ),
                    IconButton(
                      icon: const Icon(PhosphorIconsRegular.x, size: 18),
                      tooltip: l.recap_dismiss,
                      onPressed: _recaps.dismiss,
                    ),
                  ],
                ),
                Flexible(
                  child: SingleChildScrollView(
                    padding: const EdgeInsets.symmetric(horizontal: 16),
                    child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: body),
                  ),
                ),
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 4),
                    child: TextButton(
                      onPressed: () => _turnOff(context),
                      child: Text(l.recap_turn_off, style: TextStyle(color: theme.hintColor)),
                    ),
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
