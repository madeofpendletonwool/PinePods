import 'dart:async';
import 'dart:io';

import 'package:connectivity_plus/connectivity_plus.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:logging/logging.dart';
import 'package:pinepods_mobile/core/extensions.dart';
import 'package:pinepods_mobile/services/network/server_headers.dart';
import 'package:pinepods_mobile/services/network/server_identity.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Where to send a request for the user's server.
class ServerRoute {
  const ServerRoute(this.url, this.address, this.headers);

  final Uri url;

  /// The server address [url] is on.
  final String address;
  final List<ServerHeader> headers;
}

typedef AddressChecker = Future<AddressCheck> Function(
  String address, {
  ServerProof? proof,
  List<ServerHeader> headers,
  bool confirmed,
});

/// The one place that knows how to reach the user's server: its addresses, which
/// one is in use, and the custom headers.
///
/// Everything else keeps using the address the user signed in with
/// (`pinepodsServer`), including in saved downloads, queued actions and cache keys.
/// [ServerHttpClient] and the native players swap in the address in use when a
/// request is made, so nothing stored has to change when the network does.
class ServerConnection extends ChangeNotifier {
  ServerConnection({
    FlutterSecureStorage storage = const FlutterSecureStorage(),
    AddressChecker checker = checkAddress,
    Future<List<ConnectivityResult>> Function()? connectivity,
    Future<Set<String>> Function()? localAddresses,
    DateTime Function() clock = DateTime.now,
  })  : _storage = storage,
        _checker = checker,
        _connectivity = connectivity ?? Connectivity().checkConnectivity,
        _localAddresses = localAddresses ?? _interfaceAddresses,
        _clock = clock;

  static ServerConnection instance = ServerConnection();

  static const _headersKey = 'pinepods_custom_headers';
  static const _proofKey = 'pinepods_server_proof';
  static const _alternateKey = 'pinepods_server_alternate';
  static const _preferAlternateKey = 'pinepods_server_prefer_alternate';
  static const _localOnlyKey = 'pinepods_server_preferred_local_only';
  static const _confirmedKey = 'pinepods_server_confirmed';

  static const _channel = MethodChannel('com.pinepods/server_connection');

  /// How long the preferred address gets before the other one is tried as well.
  static const _headStart = Duration(milliseconds: 1500);

  /// A check older than this is repeated the next time the server is used. Shorter for
  /// plain http, where only the check says who is answering.
  static const _maxAge = Duration(minutes: 30);
  static const _maxAgeHttp = Duration(minutes: 5);

  /// How often to look, while in use, whether the device moved to another network
  /// without a connectivity event.
  static const _networkLookInterval = Duration(seconds: 10);

  /// Failures closer together than this share one check.
  static const _minCheckInterval = Duration(seconds: 3);

  final _log = Logger('ServerConnection');
  final FlutterSecureStorage _storage;
  final AddressChecker _checker;
  final Future<List<ConnectivityResult>> Function() _connectivity;
  final Future<Set<String>> Function() _localAddresses;
  final DateTime Function() _clock;

  SharedPreferences? _prefs;
  StreamSubscription<List<ConnectivityResult>>? _connectivitySub;

  String? _server;
  String? _signInServer;
  String? _alternate;
  bool _preferAlternate = false;
  bool _preferredLocalOnly = false;
  List<ServerHeader> _headers = const [];
  ServerProof? _proof;
  Set<String> _confirmed = {};

  /// The address last chosen, null when none could be used.
  String? _active;

  /// [_active] may no longer be the user's server and must be checked first.
  bool _stale = false;

  Future<void>? _checking;
  bool _checkAgain = false;
  int _generation = 0;
  DateTime? _checkedAt;
  DateTime? _failureCheckAt;
  DateTime? _networkLookAt;
  Set<String>? _network;
  Map<String, AddressCheck> _results = const {};

  /// The address the user signed in with.
  String? get server => _server;

  /// The optional second address of the same server.
  String? get alternate => _alternate;
  bool get hasAlternate => _server != null && _alternate != null;
  bool get preferAlternate => _preferAlternate;

  /// Only try the preferred address on Wi-Fi, Ethernet or a VPN.
  bool get preferredLocalOnly => _preferredLocalOnly;
  List<ServerHeader> get headers => _headers;
  ServerProof? get proof => _proof;

  /// The address requests go to now, or null when none can be used.
  String? get activeAddress => hasAlternate ? (_stale ? null : _active) : _server;

  /// What the last check found, by address.
  Map<String, AddressCheck> get results => _results;

  /// A server answers, but the app can't tell that it is the user's own.
  bool get needsConfirmation =>
      hasAlternate &&
      activeAddress == null &&
      _checking == null &&
      _results.values.any((r) => r == AddressCheck.differentServer || r == AddressCheck.unconfirmed);

  /// Whether requests need more than the plain URL.
  bool get isRouted => hasAlternate || _headers.isNotEmpty;

  /// The address to put in links meant for other people or a browser: one that
  /// works away from the local network, if there is one.
  String? get publicAddress {
    final server = _server;
    if (server == null || !hasAlternate) return server;
    bool isPublic(String a) => !HttpsUpgrade.isLocalAddress(Uri.parse(a).host);
    return isPublic(server) || !isPublic(_alternate!) ? server : _alternate;
  }

  static String normalize(String address) => address.trim().replaceAll(RegExp(r'/+$'), '');

  /// [input] as a server address, or null when it isn't one.
  static String? parseAddress(String input) {
    final address = normalize(input);
    final uri = Uri.tryParse(address);
    if (uri == null || !(uri.isScheme('http') || uri.isScheme('https')) || uri.host.isEmpty) return null;
    if (uri.userInfo.isNotEmpty || uri.hasQuery || uri.hasFragment) return null;
    return address;
  }

  /// Read the saved settings and start following the network. Called once at launch.
  Future<void> start(SharedPreferences prefs) async {
    _prefs = prefs;
    _server ??= _clean(prefs.getString('pinepods_server'));
    try {
      _headers = ServerHeader.decodeAll(await _storage.read(key: _headersKey));
      _proof = ServerProof.decode(await _storage.read(key: _proofKey));
    } catch (e) {
      _log.warning('Could not read the saved connection settings: ${e.runtimeType}');
    }
    _alternate = _clean(prefs.getString(_alternateKey));
    _preferAlternate = prefs.getBool(_preferAlternateKey) ?? false;
    _preferredLocalOnly = prefs.getBool(_localOnlyKey) ?? false;
    _confirmed = (prefs.getStringList(_confirmedKey) ?? const []).toSet();
    HttpsUpgrade.setAlternate(_alternate);

    _channel.setMethodCallHandler((call) async {
      if (call.method == 'connectionFailed') await reportFailure(call.arguments as String);
    });
    _connectivitySub ??= Connectivity().onConnectivityChanged.listen((_) => networkChanged(), onError: (_) {});
    await syncNative();
    if (hasAlternate) unawaited(recheck());
  }

  String? _clean(String? address) => address == null || address.isEmpty ? null : normalize(address);

  /// The signed-in server changed. Signing out forgets everything that belonged to it.
  void setServer(String? address) {
    final next = _clean(address);
    if (next == _server) return;
    final signedOut = _server != null && next == null;
    _server = next;
    _signInServer = null;
    if (signedOut) {
      unawaited(_setAlternate(null));
      unawaited(setHeaders(const []));
    }
    _changed();
  }

  /// The server being signed in to, so the custom headers reach it before there is an
  /// account. Only call this for an address the user has finished entering.
  void setSignInServer(String address) {
    final next = parseAddress(address);
    if (next == _signInServer) return;
    _signInServer = next;
    unawaited(syncNative());
  }

  Future<void> setHeaders(List<ServerHeader> headers) async {
    _headers = List.unmodifiable(headers);
    if (headers.isEmpty) {
      await _storage.delete(key: _headersKey);
    } else {
      await _storage.write(key: _headersKey, value: ServerHeader.encodeAll(headers));
    }
    _changed();
  }

  // ---- Matching and routing ------------------------------------------------

  /// Whether [url] is on the user's server, at any of its addresses.
  bool isServerUrl(Uri url) => _baseOf(url) != null;

  bool isServerAddress(String url) {
    final uri = Uri.tryParse(url);
    return uri != null && isServerUrl(uri);
  }

  String? _baseOf(Uri url) {
    for (final address in [_server, if (hasAlternate) _alternate, if (_server == null) _signInServer]) {
      if (address != null && _isUnder(url, Uri.parse(address))) return address;
    }
    return null;
  }

  static bool _isUnder(Uri url, Uri base) {
    final scheme = switch (url.scheme) { 'ws' => 'http', 'wss' => 'https', final s => s };
    if (scheme != base.scheme || url.host != base.host || _port(url) != _port(base)) return false;
    final path = base.path;
    return path.isEmpty || url.path == path || url.path.startsWith('$path/');
  }

  static int _port(Uri url) {
    if (url.hasPort) return url.port;
    return url.scheme == 'https' || url.scheme == 'wss' ? 443 : 80;
  }

  /// Where to send a request for [url], which must be a server URL. Waits for a check
  /// in progress. Throws a [SocketException] when no address can be used.
  Future<ServerRoute> route(Uri url) async {
    final base = _baseOf(url)!;
    if (!hasAlternate) return ServerRoute(url, base, _headers);

    await _ensureChecked();
    final address = activeAddress;
    if (address == null) {
      throw const SocketException('The PinePods server can\'t be reached at either address'); // i18n-ignore
    }
    if (address == base) return ServerRoute(url, base, _headers);

    final target = Uri.parse(address);
    final rest = url.path.substring(Uri.parse(base).path.length);
    return ServerRoute(
      Uri(
        scheme: target.scheme,
        host: target.host,
        port: target.hasPort ? target.port : null,
        path: '${target.path}$rest',
        query: url.hasQuery ? url.query : null,
      ),
      address,
      _headers,
    );
  }

  // ---- Choosing an address -------------------------------------------------

  /// Bring the choice up to date if there's a reason to. Work happens only when the
  /// server is being used; nothing polls in the background.
  Future<void> _ensureChecked() async {
    final now = _clock();
    if (_checking == null && activeAddress != null) {
      if (_networkLookAt == null || now.difference(_networkLookAt!) > _networkLookInterval) {
        _networkLookAt = now;
        final network = await _localAddresses();
        if (_network != null && !setEquals(network, _network)) _markStale();
        _network = network;
      }
    }

    final age = _checkedAt == null ? null : now.difference(_checkedAt!);
    if (activeAddress == null) {
      if (_checking == null && !_stale && age != null && age < _minCheckInterval) return;
      await (_checking ?? recheck());
    } else {
      final http = _active!.startsWith('http://');
      if (age != null && age <= (http ? _maxAgeHttp : _maxAge)) return;
      final check = recheck();
      if (http) await check;
    }
  }

  /// The device joined, left or changed networks.
  void networkChanged() {
    if (!hasAlternate) return;
    _markStale();
    unawaited(recheck(again: true));
  }

  /// Stop using a plain http address until it has been checked again: on another
  /// network the same private address can be someone else's device. An https address
  /// proves itself with its certificate.
  void _markStale() {
    if (_active != null && _active!.startsWith('http://') && !_stale) {
      _stale = true;
      unawaited(syncNative());
    }
  }

  /// A request to [address] failed at the network level. Completes once there is
  /// a current answer to which address works.
  Future<void> reportFailure(String address) async {
    if (!hasAlternate) return;
    if (_checking != null) return _checking;
    if (address != activeAddress) return;
    final now = _clock();
    if (_failureCheckAt != null && now.difference(_failureCheckAt!) < _minCheckInterval) return;
    _failureCheckAt = now;
    await recheck();
  }

  /// Work out which address to use. Joins a check already running; with [again],
  /// that one starts over because the network changed under it.
  Future<void> recheck({bool again = false}) {
    if (!hasAlternate) return Future.value();
    if (_checking != null) {
      if (again) _checkAgain = true;
      return _checking!;
    }
    return _checking = _runChecks().whenComplete(() {
      _checking = null;
      if (needsConfirmation) notifyListeners();
      if (activeAddress != null) unawaited(_maintainProof());
    });
  }

  Future<void> _runChecks() async {
    String? chosen;
    do {
      _checkAgain = false;
      final generation = ++_generation;
      _network = await _localAddresses();
      _networkLookAt = _clock();
      chosen = await _choose(generation);
      // Settings may have changed meanwhile.
      if (!hasAlternate) return;
    } while (_checkAgain);
    _checkedAt = _clock();
    _use(chosen);
  }

  void _use(String? address) {
    final before = activeAddress;
    final wasStale = _stale;
    _active = address;
    _stale = false;
    if (before == address && !wasStale) return;
    _log.info(address == null
        ? 'No server address can be used' // i18n-ignore
        : 'Using the ${address == _server ? 'sign-in' : 'second'} server address'); // i18n-ignore
    unawaited(syncNative());
    notifyListeners();
  }

  Future<String?> _choose(int generation) async {
    final preferred = _preferAlternate ? _alternate! : _server!;
    final other = _preferAlternate ? _server! : _alternate!;
    final results = <String, AddressCheck>{};
    _results = results;

    Future<bool> check(String address) async {
      final result = await _check(address);
      results[address] = result;
      return result == AddressCheck.ok;
    }

    if (_preferredLocalOnly && !await _onLocalNetwork()) return await check(other) ? other : null;

    final first = check(preferred);
    final early = await Future.any<bool?>([first, Future.delayed(_headStart, () => null)]);
    if (early == true) return preferred;

    final second = check(other);
    if (early == false) return await second ? other : null;

    final done = await Future.any([first.then((ok) => (true, ok)), second.then((ok) => (false, ok))]);
    if (done.$2) {
      if (done.$1) return preferred;
      // The preferred address may just be slow; move to it if it does answer.
      unawaited(first.then((ok) {
        if (ok && generation == _generation && _checking == null && hasAlternate && _active == other) _use(preferred);
      }));
      return other;
    }
    if (done.$1) return await second ? other : null;
    return await first ? preferred : null;
  }

  Future<AddressCheck> _check(String address) async {
    final result = await _checker(
      address,
      proof: _proof,
      headers: _headers,
      confirmed: _confirmed.contains(address),
    );
    // With nothing to compare yet, the address signed in with is used as it would be
    // on its own, and the second one waits.
    if (result == AddressCheck.unconfirmed && _proof == null && address == _server) return AddressCheck.ok;
    if (result == AddressCheck.ok && address.startsWith('https://') && _confirmed.add(address)) {
      unawaited(_prefs?.setStringList(_confirmedKey, _confirmed.toList()));
    }
    return result;
  }

  Future<bool> _onLocalNetwork() async {
    try {
      return (await _connectivity()).any((r) => switch (r) {
            ConnectivityResult.wifi || ConnectivityResult.ethernet || ConnectivityResult.vpn => true,
            ConnectivityResult.other => true, // How iOS reports a VPN.
            _ => false,
          });
    } catch (_) {
      return true;
    }
  }

  static Future<Set<String>> _interfaceAddresses() async {
    try {
      return {
        for (final i in await NetworkInterface.list())
          for (final a in i.addresses) '${i.name}|${a.address}',
      };
    } catch (_) {
      return const {};
    }
  }

  // ---- The second address ---------------------------------------------------

  /// Creates the link that identifies the server; set by the app, which has the API.
  Future<ServerProof?> Function(ServerProof? current)? createProof;

  /// Removes such a link from the server.
  Future<void> Function(ServerProof proof)? removeProof;

  Future<void>? _maintaining;

  Future<void> _maintainProof() => _maintaining ??= _doMaintainProof().whenComplete(() => _maintaining = null);

  Future<void> _doMaintainProof() async {
    final create = createProof;
    if (create == null || !hasAlternate) return;
    final current = _proof;
    final rejected = _results.values.contains(AddressCheck.differentServer);
    if (current != null && !rejected && current.expires.difference(_clock()) > const Duration(days: 60)) return;
    if (rejected && _proofRenewed) return;
    try {
      final next = await create(current);
      if (next == null || !hasAlternate) return;
      _proofRenewed = rejected;
      final isNew = next.key != current?.key;
      _proof = next;
      await _storage.write(key: _proofKey, value: next.encode());
      if (isNew) unawaited(recheck());
    } catch (e) {
      _log.fine('Could not set up the server check: ${e.runtimeType}');
    }
  }

  /// The link was replaced after an address didn't know it. Once per launch: an address
  /// that really is another server would never accept any.
  bool _proofRenewed = false;

  /// Set, change or (with null) remove the second address. Returns what was found there;
  /// it is not saved when it is not the user's server.
  Future<AddressCheck> setAlternate(String? address) async {
    if (address == null) {
      await releaseProof();
      await _setAlternate(null);
      return AddressCheck.ok;
    }
    final next = normalize(address);
    if (_proof == null && createProof != null) {
      try {
        _proof = await createProof!(null);
        if (_proof != null) await _storage.write(key: _proofKey, value: _proof!.encode());
      } catch (e) {
        _log.fine('Could not set up the server check: ${e.runtimeType}');
      }
    }
    _confirmed.remove(next);
    final result = await _check(next);
    if (result == AddressCheck.notPinepods || result == AddressCheck.differentServer) return result;
    await _setAlternate(next);
    await recheck(again: true);
    return result;
  }

  /// Take this device's link off the server, while it can still be reached and signed in to.
  Future<void> releaseProof() async {
    final proof = _proof;
    if (proof == null || activeAddress == null) return;
    try {
      await removeProof?.call(proof).timeout(const Duration(seconds: 4));
    } catch (e) {
      _log.fine('Could not remove the server check link: ${e.runtimeType}');
    }
  }

  Future<void> _setAlternate(String? address) async {
    final before = activeAddress;
    _alternate = address;
    HttpsUpgrade.setAlternate(address);
    _generation++;
    _checkedAt = null;
    _stale = false;
    _results = const {};
    if (address == null) {
      _active = null;
      _confirmed = {};
      _proofRenewed = false;
      _proof = null;
      await _storage.delete(key: _proofKey);
      _preferAlternate = false;
      _preferredLocalOnly = false;
      await _prefs?.remove(_alternateKey);
      await _prefs?.remove(_confirmedKey);
      await _prefs?.remove(_preferAlternateKey);
      await _prefs?.remove(_localOnlyKey);
    } else {
      // Keep going where the account already works until the check says otherwise.
      _active = before;
      if (before != null && before.startsWith('https://')) _confirmed.add(before);
      await _prefs?.setString(_alternateKey, address);
      await _prefs?.setStringList(_confirmedKey, _confirmed.toList());
    }
    _changed();
  }

  Future<void> setPreferAlternate(bool value) async {
    _preferAlternate = value;
    await _prefs?.setBool(_preferAlternateKey, value);
    notifyListeners();
    await recheck(again: true);
  }

  Future<void> setPreferredLocalOnly(bool value) async {
    _preferredLocalOnly = value;
    await _prefs?.setBool(_localOnlyKey, value);
    notifyListeners();
    await recheck(again: true);
  }

  /// The user says [address] is their server although it couldn't be confirmed (for
  /// example after restoring a backup). A new link is made there.
  Future<void> trust(String address) async {
    if (address != _server && address != _alternate) return;
    _proof = null;
    await _storage.delete(key: _proofKey);
    _checkedAt = _clock();
    _results = {address: AddressCheck.ok};
    _use(address);
    await _maintainProof();
  }

  // ---- Native players -------------------------------------------------------

  void _changed() {
    unawaited(syncNative());
    notifyListeners();
  }

  /// Hand the addresses and headers to the native players and artwork loaders, which
  /// keep them in memory only.
  Future<void> syncNative() async {
    try {
      await _channel.invokeMethod('configure', {
        'addresses': [
          for (final a in [_server, if (hasAlternate) _alternate, if (_server == null) _signInServer])
            ?a,
        ],
        'active': activeAddress ?? (_server == null ? _signInServer : null),
        'headers': {for (final h in _headers) h.name: h.value},
        'routed': isRouted,
      });
    } on MissingPluginException {
      // Tests, and platforms without the native player.
    } catch (e) {
      _log.warning('Could not update the native connection settings: ${e.runtimeType}');
    }
  }

  @override
  void dispose() {
    _connectivitySub?.cancel();
    super.dispose();
  }
}
