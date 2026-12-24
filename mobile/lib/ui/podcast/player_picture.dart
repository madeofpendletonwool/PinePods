import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';

/// The video of the app's player, in its own proportions.
///
/// The player only decodes video while one of these is on screen, so leaving it out is all
/// it takes to play the sound alone.
class PlayerPicture extends StatelessWidget {
  final VideoState video;

  const PlayerPicture({super.key, required this.video});

  @override
  Widget build(BuildContext context) {
    return AspectRatio(
      aspectRatio: video.aspectRatio,
      child: defaultTargetPlatform == TargetPlatform.iOS
          // Touches are for the controls above it.
          ? const IgnorePointer(child: UiKitView(viewType: 'com.pinepods/video'))
          : _TexturePicture(rotation: video.rotation),
    );
  }
}

/// iOS: completes with true once the phone is turned, or false if asked again before that.
Future<bool> waitForTurn() async {
  try {
    return await NativeAudioPlayerService.platform.invokeMethod<bool>('waitForTurn') ?? true;
  } catch (_) {
    return true;
  }
}

class _TexturePicture extends StatefulWidget {
  final int rotation;

  const _TexturePicture({required this.rotation});

  @override
  State<_TexturePicture> createState() => _TexturePictureState();
}

class _TexturePictureState extends State<_TexturePicture> {
  @override
  void initState() {
    super.initState();
    PlayerTexture.instance.acquire();
  }

  @override
  void dispose() {
    PlayerTexture.instance.release();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<({int id, bool turnsFrames})?>(
      valueListenable: PlayerTexture.instance.texture,
      builder: (context, texture, _) {
        if (texture == null) return const ColoredBox(color: Colors.black);
        return RotatedBox(
          quarterTurns: texture.turnsFrames ? 0 : widget.rotation ~/ 90,
          child: Texture(textureId: texture.id),
        );
      },
    );
  }
}

/// The one texture Android's player draws into, shared by every [PlayerPicture] and kept
/// while there is one.
class PlayerTexture {
  PlayerTexture._();

  static final instance = PlayerTexture._();
  static final _log = Logger('PlayerTexture');

  final _texture = ValueNotifier<({int id, bool turnsFrames})?>(null);
  int _users = 0;

  /// Attaching and detaching in order, whatever order the answers come in.
  Future<void> _pending = Future.value();

  ValueListenable<({int id, bool turnsFrames})?> get texture => _texture;

  void acquire() {
    if (_users++ == 0) _update();
  }

  void release() {
    if (--_users == 0) _update();
  }

  void _update() {
    _pending = _pending.then((_) async {
      final wanted = _users > 0;
      if (wanted == (_texture.value != null)) return;
      try {
        if (wanted) {
          final answer = await NativeAudioPlayerService.platform.invokeMapMethod<String, dynamic>('attachVideo');
          if (answer != null) {
            _texture.value = (id: answer['textureId'] as int, turnsFrames: answer['turnsFrames'] == true);
          }
        } else {
          _texture.value = null;
          await NativeAudioPlayerService.platform.invokeMethod('detachVideo');
        }
      } catch (e) {
        _log.warning('Could not ${wanted ? 'show' : 'hide'} the video: $e');
      }
    });
  }
}

/// Shows controls for a few seconds at a time.
class AutoHide extends ChangeNotifier {
  static const delay = Duration(seconds: 3);

  Timer? _timer;
  bool _visible = true;
  bool _held = false;

  AutoHide() {
    _restart();
  }

  bool get visible => _visible;

  /// While held the controls stay, e.g. with playback paused or a finger on them.
  set held(bool held) {
    if (held == _held) return;
    _held = held;
    if (held) _set(true);
    _restart();
  }

  void toggle() {
    _set(_held || !_visible);
    _restart();
  }

  void _restart() {
    _timer?.cancel();
    _timer = _visible && !_held ? Timer(delay, () => _set(false)) : null;
  }

  void _set(bool visible) {
    if (visible == _visible) return;
    _visible = visible;
    notifyListeners();
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }
}

/// [child] with [controls] above it that come and go with a tap.
class AutoHidingControls extends StatefulWidget {
  final Widget child;
  final Widget controls;

  /// Keeps the controls on screen.
  final bool hold;

  const AutoHidingControls({
    super.key,
    required this.child,
    required this.controls,
    this.hold = false,
  });

  @override
  State<AutoHidingControls> createState() => _AutoHidingControlsState();
}

class _AutoHidingControlsState extends State<AutoHidingControls> {
  final _autoHide = AutoHide();
  bool _touching = false;
  bool _screenReader = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // Someone using a screen reader can't see that controls are gone, or tap to get them back.
    _screenReader = MediaQuery.accessibleNavigationOf(context);
    _updateHold();
  }

  @override
  void didUpdateWidget(AutoHidingControls old) {
    super.didUpdateWidget(old);
    _updateHold();
  }

  void _updateHold() => _autoHide.held = widget.hold || _touching || _screenReader;

  void _touch(bool touching) {
    _touching = touching;
    _updateHold();
  }

  @override
  void dispose() {
    _autoHide.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      excludeFromSemantics: true,
      onTap: _autoHide.toggle,
      child: Stack(
        fit: StackFit.passthrough,
        children: [
          widget.child,
          Positioned.fill(
            child: ListenableBuilder(
              listenable: _autoHide,
              builder: (context, controls) => IgnorePointer(
                ignoring: !_autoHide.visible,
                child: AnimatedOpacity(
                  opacity: _autoHide.visible ? 1 : 0,
                  duration: const Duration(milliseconds: 200),
                  child: controls,
                ),
              ),
              child: Listener(
                onPointerDown: (_) => _touch(true),
                onPointerUp: (_) => _touch(false),
                onPointerCancel: (_) => _touch(false),
                child: widget.controls,
              ),
            ),
          ),
        ],
      ),
    );
  }
}
