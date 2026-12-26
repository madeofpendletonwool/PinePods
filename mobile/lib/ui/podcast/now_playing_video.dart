part of 'now_playing.dart';

/// The playing episode's video where it has one, else its artwork.
class _Picture extends StatelessWidget {
  final Episode episode;
  final EdgeInsets padding;

  const _Picture({required this.episode, required this.padding});

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    return StreamBuilder<VideoState>(
      stream: audioBloc.videoState,
      initialData: audioBloc.videoState?.valueOrNull,
      builder: (context, snapshot) {
        final video = snapshot.data;
        if (video?.hasVideo != true) return Padding(padding: padding, child: _Artwork(episode: episode));
        // Wide pictures need the room that square artwork leaves at the sides.
        return Padding(
          padding: padding.copyWith(left: padding.left / 4, right: padding.right / 4),
          child: Center(child: _InlineVideo(video: video!)),
        );
      },
    );
  }
}

class _InlineVideo extends StatelessWidget {
  final VideoState video;

  const _InlineVideo({required this.video});

  @override
  Widget build(BuildContext context) {
    return ClipRRect(
      borderRadius: BorderRadius.circular(12),
      child: AutoHidingControls(
        controls: Align(
          alignment: Alignment.bottomRight,
          child: Padding(
            padding: const EdgeInsets.all(8),
            child: IconButton(
              tooltip: L.of(context)!.video_full_screen,
              style: IconButton.styleFrom(backgroundColor: Colors.black54, foregroundColor: Colors.white),
              icon: const Icon(PhosphorIconsRegular.cornersOut, size: 24),
              onPressed: () => _showFullScreenVideo(context),
            ),
          ),
        ),
        child: Semantics(
          label: L.of(context)!.semantic_video_label,
          image: true,
          child: PlayerPicture(video: video),
        ),
      ),
    );
  }
}

Future<void> _showFullScreenVideo(BuildContext context) {
  // No animation: the screen turns at the same moment.
  return Navigator.of(context, rootNavigator: true).push(PageRouteBuilder<void>(
    settings: const RouteSettings(name: 'fullscreenvideo'),
    pageBuilder: (_, _, _) => const _FullScreenVideo(),
    transitionDuration: Duration.zero,
    reverseTransitionDuration: Duration.zero,
  ));
}

class _FullScreenVideo extends StatefulWidget {
  const _FullScreenVideo();

  @override
  State<_FullScreenVideo> createState() => _FullScreenVideoState();
}

class _FullScreenVideoState extends State<_FullScreenVideo> {
  StreamSubscription<VideoState>? _videoSubscription;
  VideoState _video = const VideoState.unknown();
  bool? _portrait;

  /// How the app was held before, to go back to. Counts the times full screen was opened,
  /// so that closing one doesn't change the orientation of the next.
  Orientation? _before;
  static int _opened = 0;
  final int _number = ++_opened;

  @override
  void initState() {
    super.initState();
    SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky);
    _videoSubscription = Provider.of<AudioBloc>(context, listen: false).videoState?.listen(_onVideo);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _before ??= MediaQuery.orientationOf(context);
  }

  /// Android turns back by itself once any orientation is allowed again. iOS may stay
  /// sideways, so keep it upright there until the phone is turned.
  Future<void> _restoreOrientation() async {
    if (defaultTargetPlatform == TargetPlatform.iOS && _before == Orientation.portrait) {
      await SystemChrome.setPreferredOrientations(const [DeviceOrientation.portraitUp]);
      final turned = await waitForTurn();
      if (!turned || _number != _opened) return;
    }
    await SystemChrome.setPreferredOrientations(const []);
  }

  void _onVideo(VideoState video) {
    if (!mounted) return;
    // The next episode is sound only. While it isn't known yet, wait for it.
    if (video.hasVideo == false) {
      final route = ModalRoute.of(context);
      if (route != null && route.isActive) Navigator.of(context).removeRoute(route);
      return;
    }
    if (video.width > 0 && video.isPortrait != _portrait) {
      _portrait = video.isPortrait;
      SystemChrome.setPreferredOrientations(video.isPortrait
          ? const [DeviceOrientation.portraitUp]
          : const [DeviceOrientation.landscapeLeft, DeviceOrientation.landscapeRight]);
    }
    setState(() => _video = video);
  }

  @override
  void dispose() {
    _videoSubscription?.cancel();
    _restoreOrientation();
    SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual, overlays: SystemUiOverlay.values);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final theme = Theme.of(context);

    // White on black in every theme.
    return Theme(
      data: theme.copyWith(
        scaffoldBackgroundColor: Colors.black,
        hintColor: Colors.white70,
        textTheme: theme.textTheme.apply(bodyColor: Colors.white, displayColor: Colors.white),
      ),
      child: Material(
        color: Colors.black,
        child: StreamBuilder<AudioState>(
          stream: audioBloc.playingState,
          initialData: audioBloc.playingState?.valueOrNull,
          builder: (context, snapshot) {
            final state = snapshot.data;
            final loading = state == AudioState.buffering || state == AudioState.starting;
            return AutoHidingControls(
              hold: !loading && state != AudioState.playing,
              // A dark accent can't be seen on black.
              controls: _FullScreenControls(
                accent: onColor(theme.primaryColor) == Colors.white ? Colors.white : theme.primaryColor,
              ),
              child: Stack(
                fit: StackFit.expand,
                children: [
                  Center(
                    child: _video.hasVideo == true
                        ? Semantics(
                            label: L.of(context)!.semantic_video_label,
                            image: true,
                            child: PlayerPicture(video: _video),
                          )
                        : const SizedBox.shrink(),
                  ),
                  if (loading) const Center(child: CircularProgressIndicator(color: Colors.white)),
                ],
              ),
            );
          },
        ),
      ),
    );
  }
}

class _FullScreenControls extends StatelessWidget {
  final Color accent;

  const _FullScreenControls({required this.accent});

  @override
  Widget build(BuildContext context) {
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);
    final theme = Theme.of(context);

    return DecoratedBox(
      decoration: const BoxDecoration(
        gradient: LinearGradient(
          begin: Alignment.topCenter,
          end: Alignment.bottomCenter,
          colors: [Colors.black87, Colors.black38, Colors.black38, Colors.black87],
          stops: [0, 0.3, 0.7, 1],
        ),
      ),
      child: SafeArea(
        minimum: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
        child: StreamBuilder<Episode?>(
          stream: audioBloc.nowPlaying,
          initialData: audioBloc.nowPlaying?.valueOrNull,
          builder: (context, snapshot) {
            final episode = snapshot.data;
            if (episode == null) return const SizedBox.shrink();
            return Column(
              children: [
                Row(
                  children: [
                    Expanded(
                      child: Text(
                        episode.title ?? '',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.titleMedium!.copyWith(fontWeight: FontWeight.w600),
                      ),
                    ),
                    IconButton(
                      tooltip: L.of(context)!.video_exit_full_screen,
                      color: Colors.white,
                      icon: const Icon(PhosphorIconsRegular.cornersIn, size: 26),
                      onPressed: () => Navigator.of(context).maybePop(),
                    ),
                  ],
                ),
                Expanded(child: Center(child: _Transport(episode: episode, accent: accent))),
                _ScrubBar(episode: episode, accent: accent),
              ],
            );
          },
        ),
      ),
    );
  }
}
