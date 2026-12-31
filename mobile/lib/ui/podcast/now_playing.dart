// The full-screen player, opened from the mini player.
//
// One surface: artwork, title, scrub bar, transport and a row of secondary
// actions. Up Next, chapters and show notes open as sheets above it. Each part
// listens only to the stream it shows, so a position tick repaints the scrub
// bar and nothing else.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/chapter.dart';
import 'package:pinepods_mobile/entities/episode.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/notes/listening_notes_store.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/ui/pinepods/ask.dart';
import 'package:pinepods_mobile/ui/pinepods/clips.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';
import 'package:pinepods_mobile/ui/podcast/player_position_controls.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/podcast/podcast_service.dart';
import 'package:pinepods_mobile/entities/transcript.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_nav.dart';
import 'package:pinepods_mobile/ui/podcast/person_avatar.dart';
import 'package:pinepods_mobile/ui/podcast/pinepods_up_next_view.dart';
import 'package:pinepods_mobile/ui/podcast/playback_error_listener.dart';
import 'package:pinepods_mobile/ui/podcast/player_picture.dart';
import 'package:pinepods_mobile/ui/podcast/remote_devices_button.dart';
import 'package:pinepods_mobile/ui/podcast/skip_interval_icon.dart';
import 'package:pinepods_mobile/ui/tab_navigator.dart';
import 'package:pinepods_mobile/ui/utils/artwork_colors.dart';
import 'package:pinepods_mobile/ui/widgets/placeholder_builder.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_html.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_image.dart';
import 'package:pinepods_mobile/ui/widgets/sleep_selector.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:pinepods_mobile/ui/widgets/speed_selector.dart';
import 'package:provider/provider.dart';

part 'now_playing_video.dart';

/// Opens the full-screen player above the app shell. Swipe down to close.
Future<void> showNowPlaying(BuildContext context) {
  // A modal sheet's content gets no top safe-area inset, so take the status
  // bar height from the screen opening it (or the window as a fallback).
  final view = View.of(context);
  final topInset = math.max(MediaQuery.paddingOf(context).top, view.padding.top / view.devicePixelRatio);

  return showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: true,
    backgroundColor: Colors.transparent,
    routeSettings: const RouteSettings(name: 'nowplaying'),
    builder: (_) => NowPlaying(topInset: topInset),
  );
}

/// Whether the full-screen player is open, also with something on top of it.
bool get isNowPlayingOpen => _NowPlayingState._mounted.any((s) => ModalRoute.of(s.context)?.isActive ?? false);

class NowPlaying extends StatefulWidget {
  /// Height of the status bar area the player draws behind.
  final double topInset;

  const NowPlaying({super.key, this.topInset = 0});

  @override
  State<NowPlaying> createState() => _NowPlayingState();
}

class _NowPlayingState extends State<NowPlaying> with WidgetsBindingObserver {
  static final Set<_NowPlayingState> _mounted = {};

  late double _topInset = widget.topInset;

  StreamSubscription<AudioState>? _stoppedSubscription;
  String? _artUrl;
  Color? _artColor;
  Brightness? _artBrightness;

  @override
  void initState() {
    super.initState();
    _mounted.add(this);
    WidgetsBinding.instance.addObserver(this);
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);

    // Close once nothing is playing any more.
    _stoppedSubscription = audioBloc.playingState!.where((s) => s == AudioState.stopped).take(1).listen((_) {
      if (!mounted) return;
      final navigator = Navigator.of(context);
      final route = ModalRoute.of(context);
      // Along with a full screen video or sheet above it.
      if (route != null && route.isActive) navigator.popUntil((r) => r == route);
      navigator.maybePop();
    });
  }

  @override
  void dispose() {
    _mounted.remove(this);
    WidgetsBinding.instance.removeObserver(this);
    _stoppedSubscription?.cancel();
    super.dispose();
  }

  /// Opened while the app comes to the front, the player can be there before the window
  /// says how high the status bar is.
  @override
  void didChangeMetrics() {
    final view = View.of(context);
    final inset = view.padding.top / view.devicePixelRatio;
    if (inset > _topInset) setState(() => _topInset = inset);
  }

  /// Artwork-derived accent when that setting is on, else the theme's.
  Color _accent(ThemeData theme, Episode episode) {
    final enabled = Provider.of<SettingsBloc>(context, listen: false).currentSettings.artworkAccentColors;
    if (!enabled) return theme.primaryColor;

    final url = episode.imageUrl;
    final brightness = ThemeData.estimateBrightnessForColor(theme.scaffoldBackgroundColor);
    if (url != null && url.isNotEmpty && (url != _artUrl || brightness != _artBrightness)) {
      _artUrl = url;
      _artBrightness = brightness;
      _artColor = ArtworkColors.cached(url, null, brightness);
      if (_artColor == null) {
        ArtworkColors.resolve(url, null, brightness).then((color) {
          if (mounted && color != null && url == _artUrl && brightness == _artBrightness) {
            setState(() => _artColor = color);
          }
        });
      }
    }
    return _artColor ?? theme.primaryColor;
  }

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final theme = Theme.of(context);

    return Semantics(
      label: L.of(context)!.semantics_main_player_header,
      explicitChildNodes: true,
      child: SizedBox(
        height: MediaQuery.sizeOf(context).height,
        child: StreamBuilder<Episode?>(
          stream: audioBloc.nowPlaying,
          initialData: audioBloc.nowPlaying?.valueOrNull,
          builder: (context, snapshot) {
            final episode = snapshot.data;
            if (episode == null) return const SizedBox.shrink();

            // Eases the background between colours when the episode changes.
            return TweenAnimationBuilder<Color?>(
              tween: ColorTween(end: _accent(theme, episode)),
              duration: const Duration(milliseconds: 350),
              builder: (context, accent, _) =>
                  _PlayerSurface(episode: episode, accent: accent!, topInset: _topInset),
            );
          },
        ),
      ),
    );
  }
}

class _PlayerSurface extends StatelessWidget {
  final Episode episode;
  final Color accent;
  final double topInset;

  const _PlayerSurface({required this.episode, required this.accent, required this.topInset});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final bg = theme.scaffoldBackgroundColor;
    final tint = Color.alphaBlend(accent.withOpacity(0.22), bg);

    return PlaybackErrorListener(
      child: ClipRRect(
        borderRadius: const BorderRadius.vertical(top: Radius.circular(20)),
        child: DecoratedBox(
          decoration: BoxDecoration(
            gradient: LinearGradient(
              begin: Alignment.topCenter,
              end: Alignment.bottomCenter,
              colors: [tint, bg],
              stops: const [0.0, 0.6],
            ),
          ),
          child: SafeArea(
            top: false,
            minimum: EdgeInsets.only(top: topInset),
            child: LayoutBuilder(builder: (context, constraints) {
              final wide = constraints.maxWidth > constraints.maxHeight && constraints.maxWidth >= 600;
              final controls = <Widget>[
                _TitleBlock(episode: episode, accent: accent),
                const SizedBox(height: 16),
                _ScrubBar(episode: episode, accent: accent),
                const SizedBox(height: 4),
                _Transport(episode: episode, accent: accent),
                const SizedBox(height: 16),
                _ActionRow(episode: episode, accent: accent),
              ];

              if (wide) {
                return Column(
                  children: [
                    _Header(episode: episode),
                    Expanded(
                      child: Row(
                        children: [
                          Expanded(
                            child: _withRecap(_Picture(
                              episode: episode,
                              padding: const EdgeInsets.fromLTRB(32, 8, 16, 24),
                            )),
                          ),
                          Expanded(
                            child: Padding(
                              padding: const EdgeInsets.fromLTRB(16, 0, 32, 16),
                              child: Column(mainAxisAlignment: MainAxisAlignment.center, children: controls),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ],
                );
              }

              return Column(
                children: [
                  _Header(episode: episode),
                  Expanded(
                    child: _withRecap(_Picture(
                      episode: episode,
                      padding: const EdgeInsets.fromLTRB(32, 8, 32, 24),
                    )),
                  ),
                  Padding(
                    padding: const EdgeInsets.fromLTRB(24, 0, 24, 12),
                    child: Column(children: controls),
                  ),
                ],
              );
            }),
          ),
        ),
      ),
    );
  }
}

/// The recap card covers the picture, never the controls.
Widget _withRecap(Widget picture) => Stack(
      fit: StackFit.expand,
      children: [picture, const Align(alignment: Alignment.bottomCenter, child: RecapCard())],
    );

/// Close the player and open the playing episode's podcast in the app.
void _goToPodcast(BuildContext context, Episode episode) {
  final podcastId = GlobalServices.pinepodsAudioService?.currentPodcastId;
  Navigator.of(context).maybePop();
  final appContext = tabNavigatorKey.currentContext;
  if (appContext == null) return;
  navigateToPodcastById(
    appContext,
    podcastId,
    fallbackTitle: episode.podcast,
    fallbackArtwork: episode.imageUrl,
  );
}

class _Header extends StatelessWidget {
  final Episode episode;

  const _Header({required this.episode});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final neutral = softNeutral(theme);

    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 4, 8, 0),
      child: Row(
        children: [
          IconButton(
            tooltip: L.of(context)!.minimise_player_window_button_label,
            icon: Icon(PhosphorIconsRegular.caretDown, color: neutral, size: 26),
            onPressed: () => Navigator.of(context).maybePop(),
          ),
          Expanded(
            child: InkWell(
              borderRadius: BorderRadius.circular(8),
              onTap: () => _goToPodcast(context, episode),
              child: Padding(
                padding: const EdgeInsets.symmetric(vertical: 4),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Text(
                      L.of(context)!.now_playing_caps,
                      style: theme.textTheme.labelSmall!.copyWith(color: theme.hintColor, letterSpacing: 1.2),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      episode.podcast ?? '',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.center,
                      style: theme.textTheme.labelLarge!.copyWith(fontWeight: FontWeight.w600, color: neutral),
                    ),
                  ],
                ),
              ),
            ),
          ),
          ListenableBuilder(
            listenable: ListeningNotesStore.instance,
            builder: (context, _) => ListeningNotesStore.instance.unsupported || playingNoteTarget() == null
                ? const SizedBox.shrink()
                : IconButton(
                    tooltip: L.of(context)!.listening_notes_mark,
                    icon: Icon(PhosphorIconsRegular.flag, color: neutral, size: 24),
                    onPressed: () => markCurrentMoment(context),
                  ),
          ),
          const RemoteDevicesButton(),
          PopupMenuButton<String>(
            tooltip: L.of(context)!.more_label,
            icon: Icon(PhosphorIconsRegular.dotsThree, color: neutral, size: 26),
            onSelected: (value) {
              switch (value) {
                case 'notes':
                  _showNotesSheet(context, episode);
                case 'podcast':
                  _goToPodcast(context, episode);
              }
            },
            itemBuilder: (context) => [
              PopupMenuItem(value: 'notes', child: Text(L.of(context)!.notes_label)),
              PopupMenuItem(value: 'podcast', child: Text(L.of(context)!.go_to_podcast)),
            ],
          ),
        ],
      ),
    );
  }
}

class _Artwork extends StatelessWidget {
  final Episode episode;

  const _Artwork({required this.episode});

  @override
  Widget build(BuildContext context) {
    final placeholderBuilder = PlaceholderBuilder.of(context);
    const fallback = Image(image: AssetImage('assets/images/favicon.png'));
    // Chapter artwork replaces the episode's while that chapter plays.
    final url = episode.positionalImageUrl;

    return LayoutBuilder(builder: (context, constraints) {
      final size = constraints.biggest.shortestSide;
      return Center(
        child: Semantics(
          label: L.of(context)!.semantic_podcast_artwork_label,
          child: DecoratedBox(
            decoration: BoxDecoration(
              borderRadius: BorderRadius.circular(20),
              boxShadow: [
                BoxShadow(color: Colors.black.withOpacity(0.25), blurRadius: 28, offset: const Offset(0, 10)),
              ],
            ),
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 300),
              child: url == null || url.isEmpty
                  ? SizedBox(
                      key: const ValueKey('no-art'),
                      width: size,
                      height: size,
                      child: ClipRRect(borderRadius: BorderRadius.circular(20), child: fallback),
                    )
                  : PodcastImage(
                      key: ValueKey('nowplaying$url'),
                      url: url,
                      width: size,
                      height: size,
                      fit: BoxFit.cover,
                      borderRadius: 20,
                      placeholder: placeholderBuilder?.builder()(context) ?? fallback,
                      errorPlaceholder: placeholderBuilder?.errorBuilder()(context) ?? fallback,
                    ),
            ),
          ),
        ),
      );
    });
  }
}

class _TitleBlock extends StatelessWidget {
  final Episode episode;
  final Color accent;

  const _TitleBlock({required this.episode, required this.accent});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final chapter = episode.currentChapter;

    return Column(
      children: [
        Semantics(
          container: true,
          child: Text(
            episode.title ?? '',
            textAlign: TextAlign.center,
            maxLines: 2,
            overflow: TextOverflow.ellipsis,
            style: theme.textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold, height: 1.25),
          ),
        ),
        if (chapter != null && chapter.title.trim().isNotEmpty) ...[
          const SizedBox(height: 6),
          InkWell(
            borderRadius: BorderRadius.circular(8),
            onTap: () => _showChaptersSheet(context),
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
              child: Text(
                chapter.title.trim(),
                semanticsLabel: '${L.of(context)!.semantic_current_chapter_label} ${chapter.title}',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: theme.textTheme.bodyMedium!.copyWith(color: accent, fontWeight: FontWeight.w600),
              ),
            ),
          ),
        ],
      ],
    );
  }
}

String _formatTime(Duration d) {
  final h = d.inHours;
  final m = d.inMinutes.remainder(60);
  final s = d.inSeconds.remainder(60).toString().padLeft(2, '0');
  return h > 0 ? '$h:${m.toString().padLeft(2, '0')}:$s' : '$m:$s';
}

/// Chapters shown in the table of contents, in order.
List<Chapter> _tocChapters(Episode episode) => episode.chapters.where((c) => c.toc).toList();

/// Scrub bar with the buffered range and chapter boundaries. Drag or tap to seek.
class _ScrubBar extends StatefulWidget {
  final Episode episode;
  final Color accent;

  const _ScrubBar({required this.episode, required this.accent});

  @override
  State<_ScrubBar> createState() => _ScrubBarState();
}

class _ScrubBarState extends State<_ScrubBar> {
  /// Where the finger is while dragging, as a fraction of the episode.
  double? _dragFraction;

  NoteTarget? _notesOn;
  Timer? _retryNotes;

  @override
  void initState() {
    super.initState();
    _loadNotes();
  }

  @override
  void didUpdateWidget(_ScrubBar old) {
    super.didUpdateWidget(old);
    _loadNotes();
  }

  /// The playing episode's marks and highlights, for the bar.
  void _loadNotes() {
    final target = playingNoteTarget();
    if (target == _notesOn) return;
    _notesOn = target;
    _retryNotes?.cancel();
    // After this frame: the store tells its listeners at once.
    if (target != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _fetchNotes(target));
    }
  }

  /// Tries again while the player is open: without an answer there's no clip button either.
  Future<void> _fetchNotes(NoteTarget target) async {
    final answered = await ListeningNotesStore.instance.load(target);
    if (answered || !mounted || _notesOn != target) return;
    _retryNotes = Timer(const Duration(seconds: 10), () => _fetchNotes(target));
  }

  @override
  void dispose() {
    _retryNotes?.cancel();
    super.dispose();
  }

  void _seekTo(AudioBloc audioBloc, double fraction, Duration length) {
    audioBloc.transitionPosition(length.inMilliseconds * fraction / 1000);
  }

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final theme = Theme.of(context);
    final neutral = softNeutral(theme);
    final labels = theme.textTheme.bodySmall!.copyWith(
      color: theme.hintColor,
      fontFeatures: const [FontFeature.tabularFigures()],
    );

    return StreamBuilder<PositionState>(
      stream: audioBloc.playPosition,
      initialData: audioBloc.playPosition?.valueOrNull,
      builder: (context, snapshot) {
        final data = snapshot.data;
        if (data?.live ?? false) return const LiveLabel();
        final length = data?.length ?? Duration.zero;
        final lengthMs = length.inMilliseconds;
        final canSeek = lengthMs > 0;
        double fractionOf(Duration d) => canSeek ? (d.inMilliseconds / lengthMs).clamp(0.0, 1.0) : 0.0;

        final fraction = _dragFraction ?? fractionOf(data?.position ?? Duration.zero);
        final shown = Duration(milliseconds: (lengthMs * fraction).round());
        final remaining = length - shown;
        final chapterMarks = canSeek
            ? _tocChapters(widget.episode)
                .map((c) => c.startTime * 1000 / lengthMs)
                .where((f) => f > 0 && f < 1)
                .toList()
            : const <double>[];

        final skips = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
        Duration clamp(Duration d) => d < Duration.zero ? Duration.zero : (d > length ? length : d);

        return Semantics(
          slider: true,
          label: L.of(context)!.now_playing_episode_position,
          value: _formatTime(shown),
          // Flutter requires these alongside onIncrease / onDecrease.
          increasedValue: _formatTime(clamp(shown + Duration(seconds: skips.fastForwardInterval))),
          decreasedValue: _formatTime(clamp(shown - Duration(seconds: skips.rewindInterval))),
          onIncrease: canSeek ? () => audioBloc.transitionState(TransitionState.fastforward) : null,
          onDecrease: canSeek ? () => audioBloc.transitionState(TransitionState.rewind) : null,
          child: Column(
            children: [
              LayoutBuilder(builder: (context, constraints) {
                final width = constraints.maxWidth;
                double at(Offset p) => (p.dx / width).clamp(0.0, 1.0);

                return GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onHorizontalDragStart: canSeek
                      ? (d) {
                          HapticFeedback.selectionClick();
                          setState(() => _dragFraction = at(d.localPosition));
                        }
                      : null,
                  onHorizontalDragUpdate: canSeek ? (d) => setState(() => _dragFraction = at(d.localPosition)) : null,
                  onHorizontalDragEnd: canSeek
                      ? (_) {
                          _seekTo(audioBloc, _dragFraction ?? fraction, length);
                          setState(() => _dragFraction = null);
                        }
                      : null,
                  onHorizontalDragCancel: () => setState(() => _dragFraction = null),
                  onTapUp: canSeek ? (d) => _seekTo(audioBloc, at(d.localPosition), length) : null,
                  child: SizedBox(
                    height: 32,
                    width: width,
                    child: ListenableBuilder(
                      listenable: Listenable.merge([_skippedAds, ListeningNotesStore.instance]),
                      builder: (context, _) => CustomPaint(
                        painter: _ScrubPainter(
                          played: fraction,
                          buffered: fractionOf(data?.buffered ?? Duration.zero),
                          chapterMarks: chapterMarks,
                          adRanges: canSeek
                              ? [for (final a in _skippedAds.value) (a.start * 1000 / lengthMs, a.end * 1000 / lengthMs)]
                              : const [],
                          notes: canSeek && _notesOn != null
                              ? [
                                  for (final n in ListeningNotesStore.instance.on(_notesOn!))
                                    if (n.start != null && n.start! * 1000 < lengthMs)
                                      (n.start! * 1000 / lengthMs, n.end == null ? null : n.end! * 1000 / lengthMs),
                                ]
                              : const [],
                          dragging: _dragFraction != null,
                          accent: widget.accent,
                          track: neutral.withOpacity(0.12),
                          bufferedColor: neutral.withOpacity(0.24),
                          adColor: _adColor,
                          noteColor: _noteColor,
                          gap: theme.scaffoldBackgroundColor,
                        ),
                      ),
                    ),
                  ),
                );
              }),
              Row(
                children: [
                  Text(_formatTime(shown), style: labels),
                  const Spacer(),
                  Text(
                    '-${_formatTime(remaining.isNegative ? Duration.zero : remaining)}',
                    semanticsLabel: '${L.of(context)!.now_playing_episode_time_remaining} ${_formatTime(remaining)}',
                    style: labels,
                  ),
                ],
              ),
            ],
          ),
        );
      },
    );
  }
}

/// Skipped ads, as shown on the scrub bar and in the transcript.
const _adColor = Color(0xFFF2A33A);

/// Marks and highlights on the scrub bar, and lines picked in the transcript.
const _noteColor = Color(0xFF4FB3BF);

/// The playing episode's skipped ad ranges, or none outside a tracked episode.
ValueListenable<List<({double start, double end})>> get _skippedAds =>
    GlobalServices.pinepodsAudioService?.skippedAds ?? ValueNotifier(const []);

class _ScrubPainter extends CustomPainter {
  final double played;
  final double buffered;
  final List<double> chapterMarks;

  /// Skipped ad ranges as (start, end) fractions of the episode.
  final List<(double, double)> adRanges;
  /// Marks and, with an end, highlights as fractions of the episode.
  final List<(double, double?)> notes;
  final bool dragging;
  final Color accent;
  final Color track;
  final Color bufferedColor;
  final Color adColor;
  final Color noteColor;
  final Color gap;

  _ScrubPainter({
    required this.played,
    required this.buffered,
    required this.chapterMarks,
    required this.adRanges,
    required this.notes,
    required this.dragging,
    required this.accent,
    required this.track,
    required this.bufferedColor,
    required this.adColor,
    required this.noteColor,
    required this.gap,
  });

  @override
  void paint(Canvas canvas, Size size) {
    final height = dragging ? 7.0 : 4.0;
    final top = (size.height - height) / 2;
    final radius = Radius.circular(height / 2);
    RRect bar(double from, double to) =>
        RRect.fromLTRBR(size.width * from, top, size.width * to, top + height, radius);

    canvas.drawRRect(bar(0, 1), Paint()..color = track);
    if (buffered > played) canvas.drawRRect(bar(0, buffered), Paint()..color = bufferedColor);
    canvas.drawRRect(bar(0, played), Paint()..color = accent);

    final adPaint = Paint()..color = adColor.withOpacity(0.85);
    for (final (start, end) in adRanges) {
      canvas.drawRRect(bar(start.clamp(0.0, 1.0), end.clamp(0.0, 1.0)), adPaint);
    }

    // Chapter boundaries as small gaps in the bar.
    final gapPaint = Paint()..color = gap;
    for (final mark in chapterMarks) {
      final x = size.width * mark;
      canvas.drawRect(Rect.fromLTWH(x - 1, top, 2, height), gapPaint);
    }

    // Notes stand a little taller than the bar, so they show over both halves of it.
    for (final (start, end) in notes) {
      final x = size.width * start;
      if (end != null) {
        canvas.drawRRect(
          RRect.fromLTRBR(x, top - 2, size.width * end.clamp(0.0, 1.0), top + height + 2, const Radius.circular(2)),
          Paint()..color = noteColor.withOpacity(0.45),
        );
      }
      canvas.drawRRect(
        RRect.fromLTRBR(x - 1.5, top - 4, x + 1.5, top + height + 4, const Radius.circular(1.5)),
        Paint()..color = noteColor,
      );
    }

    canvas.drawCircle(
      Offset(size.width * played, size.height / 2),
      dragging ? 9 : 6,
      Paint()..color = accent,
    );
  }

  @override
  bool shouldRepaint(_ScrubPainter old) =>
      old.played != played ||
      old.buffered != buffered ||
      old.dragging != dragging ||
      old.accent != accent ||
      old.track != track ||
      old.chapterMarks.length != chapterMarks.length ||
      old.adRanges.length != adRanges.length ||
      !listEquals(old.notes, notes);
}

class _Transport extends StatelessWidget {
  final Episode episode;
  final Color accent;

  const _Transport({required this.episode, required this.accent});

  /// Seek to the previous chapter, or back to the start of this one if it has
  /// been playing for more than a few seconds.
  void _previousChapter(AudioBloc audioBloc, List<Chapter> chapters) {
    final position = audioBloc.playPosition?.valueOrNull?.position.inMilliseconds ?? 0;
    final seconds = position / 1000;
    final current = chapters.lastIndexWhere((c) => c.startTime <= seconds);
    if (current < 0) return;
    final target = seconds - chapters[current].startTime > 3 || current == 0 ? current : current - 1;
    audioBloc.transitionPosition(chapters[target].startTime);
  }

  void _nextChapter(AudioBloc audioBloc, List<Chapter> chapters) {
    final position = audioBloc.playPosition?.valueOrNull?.position.inMilliseconds ?? 0;
    final next = chapters.indexWhere((c) => c.startTime > position / 1000);
    if (next >= 0) audioBloc.transitionPosition(chapters[next].startTime);
  }

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    final neutral = softNeutral(Theme.of(context));
    final chapters = _tocChapters(episode);

    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceEvenly,
      children: [
        if (chapters.length > 1)
          IconButton(
            tooltip: L.of(context)!.previous_chapter,
            iconSize: 28,
            color: neutral,
            icon: const Icon(PhosphorIconsFill.skipBack),
            onPressed: () => _previousChapter(audioBloc, chapters),
          ),
        _SkipButton(
          icon: PhosphorIconsRegular.arrowCounterClockwise,
          seconds: settings.rewindInterval,
          tooltip: L.of(context)!.rewind_button_label,
          onTap: () => audioBloc.transitionState(TransitionState.rewind),
        ),
        _PlayButton(accent: accent),
        _SkipButton(
          icon: PhosphorIconsRegular.arrowClockwise,
          seconds: settings.fastForwardInterval,
          tooltip: L.of(context)!.fast_forward_button_label,
          onTap: () => audioBloc.transitionState(TransitionState.fastforward),
        ),
        if (chapters.length > 1)
          IconButton(
            tooltip: L.of(context)!.next_chapter,
            iconSize: 28,
            color: neutral,
            icon: const Icon(PhosphorIconsFill.skipForward),
            onPressed: () => _nextChapter(audioBloc, chapters),
          ),
      ],
    );
  }
}

/// Rewind / fast-forward with the interval written inside the arrow.
class _SkipButton extends StatelessWidget {
  final IconData icon;
  final int seconds;
  final String tooltip;
  final VoidCallback onTap;

  const _SkipButton({required this.icon, required this.seconds, required this.tooltip, required this.onTap});

  @override
  Widget build(BuildContext context) {
    final neutral = softNeutral(Theme.of(context));
    return Tooltip(
      message: tooltip,
      child: InkResponse(
        radius: 34,
        onTap: () {
          HapticFeedback.lightImpact();
          onTap();
        },
        child: SizedBox(
          width: 64,
          height: 64,
          child: Center(
            child: SkipIntervalIcon(icon: icon, seconds: seconds, color: neutral, semanticLabel: tooltip),
          ),
        ),
      ),
    );
  }
}

class _PlayButton extends StatelessWidget {
  final Color accent;

  const _PlayButton({required this.accent});

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final fg = onColor(accent);

    return StreamBuilder<AudioState>(
      stream: audioBloc.playingState,
      initialData: audioBloc.playingState?.valueOrNull,
      builder: (context, snapshot) {
        final state = snapshot.data;
        final playing = state == AudioState.playing;
        final loading = state == AudioState.buffering || state == AudioState.starting;
        final failed = state == AudioState.error;
        final label = playing ? L.of(context)!.pause_button_label : L.of(context)!.play_button_label;

        return SizedBox(
          width: 88,
          height: 88,
          child: Stack(
            alignment: Alignment.center,
            children: [
              if (loading)
                SizedBox(
                  width: 86,
                  height: 86,
                  child: CircularProgressIndicator(strokeWidth: 3, color: accent),
                ),
              Material(
                color: accent,
                shape: const CircleBorder(),
                elevation: 2,
                child: InkWell(
                  customBorder: const CircleBorder(),
                  onTap: () {
                    HapticFeedback.mediumImpact();
                    audioBloc.transitionState(playing ? TransitionState.pause : TransitionState.play);
                  },
                  child: SizedBox(
                    width: 74,
                    height: 74,
                    child: Icon(
                      failed
                          ? PhosphorIconsBold.arrowClockwise
                          : playing
                              ? PhosphorIconsFill.pause
                              : PhosphorIconsFill.play,
                      size: 34,
                      color: fg,
                      semanticLabel: failed ? 'Retry' : label,
                    ),
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _ActionRow extends StatelessWidget {
  final Episode episode;
  final Color accent;

  const _ActionRow({required this.episode, required this.accent});

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final l = L.of(context)!;

    final actions = [
      StreamBuilder<double>(
        stream: audioBloc.currentSpeed,
        initialData: audioBloc.currentSpeed?.valueOrNull ?? 1.0,
        builder: (context, snapshot) {
          final speed = snapshot.data ?? 1.0;
          final text = speed == speed.roundToDouble() ? '${speed.toInt()}×' : '${speed.toStringAsFixed(1)}×';
          return _Action(
            label: l.playback_speed_label,
            semanticLabel: '${l.playback_speed_label} $text',
            active: speed != 1.0,
            accent: accent,
            icon: Text(text, style: const TextStyle(fontSize: 16, fontWeight: FontWeight.w700)),
            onTap: () => _showSheet(context, const SpeedSlider()),
          );
        },
      ),
      StreamBuilder<Sleep>(
        stream: audioBloc.sleepStream,
        initialData: Sleep(type: SleepType.none),
        builder: (context, snapshot) {
          final active = (snapshot.data?.type ?? SleepType.none) != SleepType.none;
          return _Action(
            label: l.sleep_timer_label,
            active: active,
            accent: accent,
            icon: Icon(active ? PhosphorIconsFill.moon : PhosphorIconsRegular.moon, size: 22),
            onTap: () => _showSheet(context, const SleepSlider(), scrollControlled: true),
          );
        },
      ),
      if (_tocChapters(episode).isNotEmpty)
        _Action(
          label: l.chapters_label,
          accent: accent,
          icon: const Icon(PhosphorIconsRegular.listNumbers, size: 22),
          onTap: () => _showChaptersSheet(context),
        ),
      ValueListenableBuilder<List<TranscriptCue>>(
        valueListenable: _transcriptCues,
        builder: (context, cues, _) => cues.isEmpty && !episode.hasTranscripts
            ? const SizedBox.shrink()
            : _Action(
                label: l.transcript_label,
                accent: accent,
                icon: const Icon(PhosphorIconsRegular.article, size: 22),
                onTap: () => _showTranscriptSheet(context, episode),
              ),
      ),
      ListenableBuilder(
        listenable: ListeningNotesStore.instance,
        builder: (context, _) => !ListeningNotesStore.instance.clips || playingNoteTarget() == null
            ? const SizedBox.shrink()
            : _Action(
                label: l.clips_clip,
                semanticLabel: l.clips_clip_now,
                accent: accent,
                icon: const Icon(PhosphorIconsRegular.scissors, size: 22),
                onTap: () => clipCurrentMoment(context),
              ),
      ),
      _Action(
        label: l.up_next_queue_label,
        accent: accent,
        icon: const Icon(PhosphorIconsRegular.queue, size: 22),
        onTap: () => _showUpNextSheet(context),
      ),
    ];
    // A phone is too narrow for all the labels side by side.
    return Row(
      mainAxisAlignment: MainAxisAlignment.spaceEvenly,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [for (final action in actions) Flexible(child: action)],
    );
  }
}

class _Action extends StatelessWidget {
  final String label;
  final String? semanticLabel;
  final Widget icon;
  final VoidCallback onTap;
  final bool active;
  final Color accent;

  const _Action({
    required this.label,
    required this.icon,
    required this.onTap,
    required this.accent,
    this.semanticLabel,
    this.active = false,
  });

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final color = active ? accent : softNeutral(theme).withOpacity(0.85);

    return Semantics(
      button: true,
      label: semanticLabel ?? label,
      excludeSemantics: true,
      child: InkWell(
        borderRadius: BorderRadius.circular(14),
        onTap: onTap,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 6),
          child: IconTheme.merge(
            data: IconThemeData(color: color),
            child: DefaultTextStyle.merge(
              style: TextStyle(color: color),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  SizedBox(height: 26, child: Center(child: icon)),
                  const SizedBox(height: 4),
                  Text(
                    label,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    textAlign: TextAlign.center,
                    style: theme.textTheme.labelSmall!.copyWith(color: color, letterSpacing: 0.2, height: 1.15),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}

// Sheets opened from the player.

Future<void> _showSheet(BuildContext context, Widget child, {bool scrollControlled = false}) {
  return showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: scrollControlled,
    backgroundColor: Theme.of(context).secondaryHeaderColor,
    builder: (_) => child,
  );
}

/// A sheet the user can drag between a partial and nearly full height, with
/// a handle and title; [builder] gets the sheet's scroll controller.
Future<void> _showDraggableSheet(
  BuildContext context, {
  required String title,
  required Widget Function(BuildContext context, ScrollController controller) builder,
}) {
  return showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: true,
    backgroundColor: Theme.of(context).secondaryHeaderColor,
    builder: (context) => DraggableScrollableSheet(
      expand: false,
      initialChildSize: 0.6,
      minChildSize: 0.35,
      maxChildSize: 0.92,
      builder: (context, controller) => Column(
        children: [
          const _SheetHandle(),
          Padding(
            padding: const EdgeInsets.fromLTRB(20, 4, 20, 8),
            child: Align(
              alignment: Alignment.centerLeft,
              child: Text(title, style: Theme.of(context).textTheme.titleLarge!.copyWith(fontWeight: FontWeight.bold)),
            ),
          ),
          Expanded(child: builder(context, controller)),
        ],
      ),
    ),
  );
}

class _SheetHandle extends StatelessWidget {
  const _SheetHandle();

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 10),
      child: Container(
        width: 36,
        height: 4,
        decoration: BoxDecoration(
          color: softNeutral(Theme.of(context)).withOpacity(0.25),
          borderRadius: BorderRadius.circular(2),
        ),
      ),
    );
  }
}

void _showChaptersSheet(BuildContext context) {
  _showDraggableSheet(
    context,
    title: L.of(context)!.chapters_label,
    builder: (context, controller) => _ChapterList(controller: controller),
  );
}

void _showNotesSheet(BuildContext context, Episode episode) {
  _showDraggableSheet(
    context,
    title: L.of(context)!.notes_label,
    builder: (context, controller) => SingleChildScrollView(
      controller: controller,
      padding: const EdgeInsets.fromLTRB(12, 0, 12, 24),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (episode.persons.isNotEmpty)
            SizedBox(
              height: 120,
              child: ListView.builder(
                scrollDirection: Axis.horizontal,
                itemCount: episode.persons.length,
                itemBuilder: (context, index) => PersonAvatar(person: episode.persons[index]),
              ),
            ),
          PodcastHtml(content: episode.content ?? episode.description ?? ''),
        ],
      ),
    ),
  );
}

void _showUpNextSheet(BuildContext context) {
  showModalBottomSheet<void>(
    context: context,
    useRootNavigator: true,
    isScrollControlled: true,
    backgroundColor: Theme.of(context).secondaryHeaderColor,
    builder: (context) => SizedBox(
      height: MediaQuery.sizeOf(context).height * 0.7,
      child: const Column(
        children: [
          _SheetHandle(),
          Expanded(child: PinepodsUpNextView()),
        ],
      ),
    ),
  );
}

class _ChapterList extends StatefulWidget {
  final ScrollController controller;

  const _ChapterList({required this.controller});

  @override
  State<_ChapterList> createState() => _ChapterListState();
}

class _ChapterListState extends State<_ChapterList> {
  static const _rowHeight = 56.0;
  bool _scrolledToCurrent = false;

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final theme = Theme.of(context);

    return StreamBuilder<Episode?>(
      stream: audioBloc.nowPlaying,
      initialData: audioBloc.nowPlaying?.valueOrNull,
      builder: (context, snapshot) {
        final episode = snapshot.data;
        final chapters = episode == null ? const <Chapter>[] : _tocChapters(episode);
        final current = chapters.indexWhere((c) => c == episode?.currentChapter);

        // Open with the current chapter in view.
        if (!_scrolledToCurrent && current > 1) {
          _scrolledToCurrent = true;
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (widget.controller.hasClients) widget.controller.jumpTo((current - 1) * _rowHeight);
          });
        }

        return ListView.builder(
          controller: widget.controller,
          itemExtent: _rowHeight,
          itemCount: chapters.length,
          itemBuilder: (context, index) {
            final chapter = chapters[index];
            final selected = index == current;
            final color = selected ? theme.primaryColor : softNeutral(theme);
            return InkWell(
              onTap: () => audioBloc.transitionPosition(chapter.startTime),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 20),
                child: Row(
                  children: [
                    SizedBox(
                      width: 32,
                      child: Text('${index + 1}', style: theme.textTheme.bodyMedium!.copyWith(color: theme.hintColor)),
                    ),
                    Expanded(
                      child: Text(
                        chapter.title.trim(),
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.bodyLarge!.copyWith(
                          color: color,
                          fontWeight: selected ? FontWeight.w700 : FontWeight.normal,
                        ),
                      ),
                    ),
                    const SizedBox(width: 12),
                    Text(
                      _formatTime(Duration(milliseconds: (chapter.startTime * 1000).round())),
                      style: theme.textTheme.bodySmall!.copyWith(
                        color: theme.hintColor,
                        fontFeatures: const [FontFeature.tabularFigures()],
                      ),
                    ),
                  ],
                ),
              ),
            );
          },
        );
      },
    );
  }
}

/// The playing episode's AI transcript, or none outside a tracked episode.
ValueListenable<List<TranscriptCue>> get _transcriptCues =>
    GlobalServices.pinepodsAudioService?.transcriptCues ?? ValueNotifier(const []);

void _showTranscriptSheet(BuildContext context, Episode episode) {
  _showDraggableSheet(
    context,
    title: L.of(context)!.transcript_label,
    builder: (context, controller) => _TranscriptList(controller: controller, episode: episode),
  );
}

/// The transcript, following playback. Uses the server's AI transcript, else
/// the feed's own (Podcast 2.0) transcript. Tap a line to play from it.
class _TranscriptList extends StatefulWidget {
  final ScrollController controller;
  final Episode episode;

  const _TranscriptList({required this.controller, required this.episode});

  @override
  State<_TranscriptList> createState() => _TranscriptListState();
}

class _TranscriptListState extends State<_TranscriptList> {
  /// Rough row height, used to jump near a line before it has been built.
  static const _estimatedRowHeight = 56.0;

  List<TranscriptCue>? _cues;
  bool _failed = false;
  int _current = -1;
  bool _follow = true;

  /// First and last line picked for a highlight; a long press starts picking.
  (int, int)? _picked;
  final _currentKey = GlobalKey();
  StreamSubscription<PositionState>? _positionSubscription;

  @override
  void initState() {
    super.initState();
    final ai = _transcriptCues.value;
    if (ai.isNotEmpty) {
      _cues = ai;
    } else {
      _loadFeedTranscript();
    }

    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    _positionSubscription = audioBloc.playPosition?.listen((p) => _onPosition(p.position));
    final now = audioBloc.playPosition?.valueOrNull?.position;
    if (now != null) _onPosition(now, jump: true);
  }

  @override
  void dispose() {
    _positionSubscription?.cancel();
    super.dispose();
  }

  Future<void> _loadFeedTranscript() async {
    final urls = widget.episode.transcriptUrls;
    if (urls.isEmpty) {
      setState(() => _failed = true);
      return;
    }
    // Timed formats first; HTML has no timings.
    final url = urls.firstWhere((u) => u.type != TranscriptFormat.html, orElse: () => urls.first);
    try {
      final transcript =
          await Provider.of<PodcastService>(context, listen: false).loadTranscriptByUrl(transcriptUrl: url);
      final cues = [
        for (final s in transcript.subtitles)
          if ((s.data ?? '').trim().isNotEmpty)
            TranscriptCue(
              start: s.start.inMilliseconds / 1000,
              end: (s.end ?? s.start).inMilliseconds / 1000,
              text: _plainText(s.data!),
            ),
      ];
      if (!mounted) return;
      setState(() {
        _cues = cues;
        _failed = cues.isEmpty;
      });
      final now = Provider.of<AudioBloc>(context, listen: false).playPosition?.valueOrNull?.position;
      if (now != null) _onPosition(now, jump: true);
    } catch (_) {
      if (mounted) setState(() => _failed = true);
    }
  }

  bool _isPicked(int index) => switch (_picked) {
        (final first, final last) => index >= first && index <= last,
        null => false,
      };

  /// Pick a line, or stretch what's picked to it.
  void _pick(int index) {
    if (playingNoteTarget() == null || ListeningNotesStore.instance.unsupported) return;
    HapticFeedback.selectionClick();
    setState(() {
      _follow = false;
      _picked = switch (_picked) {
        (final first, _) when index >= first => (first, index),
        (_, final last) => (index, last),
        null => (index, index),
      };
    });
  }

  void _makeHighlight(double start, double end) {
    final target = playingNoteTarget();
    setState(() => _picked = null);
    if (target == null || end <= start) return;
    showNoteEditor(
      context,
      ListeningNote(
        clientId: ListeningNotesStore.newClientId(),
        item: target.item,
        episodeId: target.id,
        podcastId: GlobalServices.pinepodsAudioService?.currentPodcastId,
        start: start,
        end: end,
        episodeTitle: widget.episode.title,
        podcastName: widget.episode.podcast,
        artwork: widget.episode.imageUrl,
      ),
      mode: NoteEditorMode.create,
    );
  }

  void _makeClip(double start, double end) {
    final target = playingNoteTarget();
    setState(() => _picked = null);
    if (target == null || end <= start) return;
    unawaited(createClip(context, target, start, end));
  }

  static String _plainText(String data) => data
      .replaceAll('{{HTMLFULL}}', '')
      .replaceAll(RegExp(r'<[^>]*>'), ' ')
      .replaceAll(RegExp(r'\s+'), ' ')
      .trim();

  void _onPosition(Duration position, {bool jump = false}) {
    final cues = _cues;
    if (cues == null || cues.isEmpty) return;
    final seconds = position.inMilliseconds / 1000;
    final index = cues.lastIndexWhere((c) => c.start <= seconds);
    if (index == _current && !jump) return;
    if (mounted) setState(() => _current = index);
    if (_follow && index >= 0) _scrollToCurrent(jump: jump);
  }

  void _scrollToCurrent({bool jump = false}) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !widget.controller.hasClients) return;
      final row = _currentKey.currentContext;
      if (row != null) {
        Scrollable.ensureVisible(row, alignment: 0.3, duration: Duration(milliseconds: jump ? 0 : 300));
      } else {
        // Not built yet: jump close to it, then settle on it next frame.
        final max = widget.controller.position.maxScrollExtent;
        widget.controller.jumpTo(((_current - 2) * _estimatedRowHeight).clamp(0.0, max));
        WidgetsBinding.instance.addPostFrameCallback((_) {
          final settled = _currentKey.currentContext;
          if (settled != null) Scrollable.ensureVisible(settled, alignment: 0.3);
        });
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final cues = _cues;

    if (cues == null && !_failed) return const Center(child: CircularProgressIndicator());
    if (cues == null || cues.isEmpty) {
      return Center(
        child: Text(L.of(context)!.no_transcript_available, style: theme.textTheme.bodyMedium!.copyWith(color: theme.hintColor)),
      );
    }

    return Stack(
      children: [
        NotificationListener<UserScrollNotification>(
          onNotification: (n) {
            if (n.direction != ScrollDirection.idle && _follow) setState(() => _follow = false);
            return false;
          },
          child: ValueListenableBuilder<List<({double start, double end})>>(
            valueListenable: _skippedAds,
            builder: (context, ads, _) => ListView.builder(
              controller: widget.controller,
              padding: const EdgeInsets.fromLTRB(12, 0, 12, 72),
              itemCount: cues.length,
              itemBuilder: (context, index) {
                final cue = cues[index];
                final current = index == _current;
                final isAd = ads.any((a) => cue.start < a.end && cue.end > a.start);
                return InkWell(
                  key: current ? _currentKey : null,
                  borderRadius: BorderRadius.circular(10),
                  onTap: () => _picked == null ? audioBloc.transitionPosition(cue.start) : _pick(index),
                  onLongPress: () => _pick(index),
                  child: Container(
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 8),
                    decoration: BoxDecoration(
                      color: _isPicked(index)
                          ? _noteColor.withOpacity(0.25)
                          : isAd
                              ? _adColor.withOpacity(0.12)
                              : null,
                      borderRadius: BorderRadius.circular(10),
                    ),
                    child: Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        SizedBox(
                          width: 52,
                          child: Text(
                            _formatTime(Duration(milliseconds: (cue.start * 1000).round())),
                            style: theme.textTheme.bodySmall!.copyWith(
                              color: theme.hintColor,
                              fontFeatures: const [FontFeature.tabularFigures()],
                            ),
                          ),
                        ),
                        Expanded(
                          child: Text(
                            cue.text,
                            style: theme.textTheme.bodyLarge!.copyWith(
                              height: 1.35,
                              color: current ? theme.primaryColor : softNeutral(theme).withOpacity(0.8),
                              fontWeight: current ? FontWeight.w600 : FontWeight.normal,
                              fontStyle: isAd ? FontStyle.italic : FontStyle.normal,
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                );
              },
            ),
          ),
        ),
        if (_picked case (final first, final last))
          Positioned(
            bottom: 16,
            left: 12,
            right: 12,
            child: Wrap(
              alignment: WrapAlignment.center,
              spacing: 8,
              runSpacing: 8,
              children: [
                FilterPill(
                  label: L.of(context)!.cancel_button_label,
                  icon: PhosphorIconsRegular.x,
                  selected: false,
                  onTap: () => setState(() => _picked = null),
                ),
                FilterPill(
                  label: L.of(context)!.listening_notes_make_highlight(last - first + 1),
                  icon: PhosphorIconsRegular.highlighter,
                  selected: true,
                  onTap: () => _makeHighlight(cues[first].start, cues[last].end),
                ),
                if (ListeningNotesStore.instance.clips)
                  FilterPill(
                    label: L.of(context)!.clips_make,
                    icon: PhosphorIconsRegular.scissors,
                    selected: true,
                    onTap: () => _makeClip(cues[first].start, cues[last].end),
                  ),
              ],
            ),
          )
        else if (!_follow)
          Positioned(
            bottom: 16,
            left: 0,
            right: 0,
            child: Center(
              child: FilterPill(
                label: L.of(context)!.follow_along,
                icon: PhosphorIconsRegular.arrowDown,
                selected: true,
                onTap: () {
                  setState(() => _follow = true);
                  _scrollToCurrent();
                },
              ),
            ),
          ),
      ],
    );
  }
}
