// The inbox count on the app icon. Off until turned on in the inbox settings, and only on iPhone
// and iPad: Android has no badge an app can set without a notification.
import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

class InboxBadge {
  InboxBadge({bool? available, PinepodsService? service})
      : available = available ?? Platform.isIOS,
        _service = service ?? PinepodsService();

  static InboxBadge instance = InboxBadge();

  static const _channel = MethodChannel('com.pinepods/app_badge');
  static const _key = 'inbox_badge';

  /// The device can show it.
  final bool available;
  final PinepodsService _service;

  /// The user turned it on.
  final ValueNotifier<bool> enabled = ValueNotifier(false);

  String? _account;
  Timer? _timer;
  DateTime? _due;
  // The latest refresh; an answer to an earlier one is dropped.
  int _asked = 0;

  /// Follow who is signed in: the badge goes with the account. Null when signed out.
  Future<void> syncAccount(String? server, String? apiKey) async {
    if (!available) return;
    final account = server == null || apiKey == null ? null : '$server|$apiKey';
    if (account == _account && account != null) return;
    _account = account;
    _cancel();
    if (account == null) {
      PinepodsService.onInboxMayChange = null;
      await _show(0);
      return;
    }
    _service.setCredentials(server!, apiKey!);
    PinepodsService.onInboxMayChange = changed;
    final on = (await SharedPreferences.getInstance()).getBool(_key) ?? false;
    if (account != _account) return;
    enabled.value = on;
    if (on) await refresh();
  }

  /// Turn it on or off. Turning it on asks for permission; returns whether it is on now.
  Future<bool> setEnabled(bool on) async {
    if (!available) return false;
    if (on) on = await _invoke('request') == true;
    enabled.value = on;
    await (await SharedPreferences.getInstance()).setBool(_key, on);
    if (on) {
      await refresh();
    } else {
      _cancel();
      await _show(0);
    }
    return on;
  }

  /// Show the count the server has now; without an answer the old one stays.
  Future<void> refresh() async {
    if (!available || !enabled.value || _account == null) return;
    _cancel();
    final asked = _asked;
    final int count;
    try {
      count = await _service.getInboxCount();
    } catch (_) {
      return;
    }
    if (asked == _asked) await _show(count);
  }

  /// Something happened that can change the count: refresh shortly, once for several changes.
  /// Progress is saved all the time while playing, so it waits longer.
  void changed({bool progress = false}) {
    if (!available || !enabled.value || _account == null) return;
    final wait = progress ? const Duration(minutes: 1) : const Duration(seconds: 2);
    final due = DateTime.now().add(wait);
    if (_due != null && !due.isBefore(_due!)) return;
    _timer?.cancel();
    _due = due;
    _timer = Timer(wait, refresh);
  }

  void _cancel() {
    _asked++;
    _timer?.cancel();
    _timer = null;
    _due = null;
  }

  Future<void> _show(int count) => _invoke('set', count);

  Future<Object?> _invoke(String method, [Object? argument]) async {
    try {
      return await _channel.invokeMethod<Object?>(method, argument);
    } on PlatformException catch (_) {
      return null;
    } on MissingPluginException catch (_) {
      return null;
    }
  }
}
