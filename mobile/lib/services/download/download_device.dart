import 'dart:io';

import 'package:connectivity_plus/connectivity_plus.dart';
import 'package:flutter/services.dart';
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/l10n/L.dart';

/// How the phone is connected, as far as downloading is concerned. A metered Wi-Fi
/// (another phone's hotspot, say) costs data just as mobile data does.
enum NetworkKind { none, wifi, metered, mobile }

typedef StorageSpace = ({int free, int total});

/// What the download queue needs from the phone itself.
class DownloadDevice {
  static const _channel = MethodChannel('com.pinepods/downloads');
  static final _log = Logger('DownloadDevice');

  /// Opens the downloads page when the notification is tapped.
  static void onNotificationTapped(void Function() open) {
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'openDownloads') open();
    });
  }

  /// The notification that started the app, if one did.
  static Future<bool> openedFromNotification() async {
    if (!Platform.isAndroid) return false;
    try {
      return await _channel.invokeMethod<bool>('openedFromNotification') ?? false;
    } catch (_) {
      return false;
    }
  }

  /// Space on the volume holding [path], or null when the phone won't say.
  static Future<StorageSpace?> space(String path) async {
    try {
      final space = await _channel.invokeMapMethod<String, Object?>('space', {'path': path});
      final free = space?['free'], total = space?['total'];
      if (free is int && total is int && total > 0) return (free: free, total: total);
    } catch (e) {
      _log.fine('No storage figures: ${e.runtimeType}');
    }
    return null;
  }

  static Future<NetworkKind> network() async {
    List<ConnectivityResult> links;
    try {
      links = await Connectivity().checkConnectivity();
    } catch (_) {
      return NetworkKind.wifi;
    }
    final onWifi = links.contains(ConnectivityResult.wifi) || links.contains(ConnectivityResult.ethernet);
    if (!onWifi && links.contains(ConnectivityResult.mobile)) return NetworkKind.mobile;
    if (links.every((l) => l == ConnectivityResult.none)) return NetworkKind.none;
    try {
      if (await _channel.invokeMethod<bool>('isMetered') ?? false) return NetworkKind.metered;
    } catch (_) {
      // Not on this platform.
    }
    return NetworkKind.wifi;
  }

  static Stream<void> get networkChanges => Connectivity().onConnectivityChanged;

  /// The one notification for everything being downloaded (Android). [progress] out of
  /// 1000, or null once it's over.
  static Future<void> notify({required String title, required String text, int? progress}) async {
    if (!Platform.isAndroid) return;
    try {
      await _channel.invokeMethod<void>('notify', {
        'channel': L.current.device_downloads,
        'title': title,
        'text': text,
        'progress': progress,
      });
    } catch (e) {
      _log.fine('No notification: ${e.runtimeType}');
    }
  }

  static Future<void> clearNotification() async {
    if (!Platform.isAndroid) return;
    try {
      await _channel.invokeMethod<void>('clearNotification');
    } catch (_) {
      // Nothing to clear.
    }
  }
}
