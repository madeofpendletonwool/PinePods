import 'package:flutter/services.dart';

/// Taps on the home-screen widget or the playback notification, which ask to see the
/// full-screen player (Android).
class OpenPlayerRequests {
  static const _channel = MethodChannel('com.pinepods/open_player');

  /// Calls [open] for each tap, also for the one that started the app.
  static Future<void> listen(void Function() open) async {
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'openPlayer') open();
    });
    try {
      if (await _channel.invokeMethod<bool>('takeRequest') ?? false) open();
    } catch (_) {
      // Not on this platform.
    }
  }

  /// Ignores taps from now on; without a handler they would be kept for later.
  static void stop() => _channel.setMethodCallHandler((_) async {});
}
