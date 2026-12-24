import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:pinepods_mobile/services/network/server_connection.dart';

class _PlainOverrides extends HttpOverrides {}

/// A dart:io client that knows nothing about the user's server: no address
/// switching and no custom headers.
HttpClient rawHttpClient() => _PlainOverrides().createHttpClient(null);

/// Makes every `HttpClient()` in the app (package:http, image loading, websockets,
/// dio) a [ServerHttpClient], so no call site has to know about server addresses or
/// custom headers.
///
/// Install it with [HttpOverrides.runWithHttpOverrides]: podcast_search replaces
/// `HttpOverrides.global` on each feed load, and a zone's override wins over that.
class ServerHttpOverrides extends HttpOverrides {
  ServerHttpOverrides(this.connection);

  final ServerConnection connection;

  @override
  HttpClient createHttpClient(SecurityContext? context) =>
      ServerHttpClient(super.createHttpClient(context), connection);
}

/// Sends requests for the user's server to whichever of its addresses is in use,
/// with the custom headers. Requests for any other host pass through untouched.
class ServerHttpClient implements HttpClient {
  ServerHttpClient(this._inner, this._connection);

  final HttpClient _inner;
  final ServerConnection _connection;

  /// How long to wait for a connection before trying the other address.
  static const _connectTimeout = Duration(seconds: 6);

  @override
  Future<HttpClientRequest> openUrl(String method, Uri url) async {
    if (!_connection.isServerUrl(url)) return _inner.openUrl(method, url);
    final (request, address) = await _openServer(method, url);
    return _ServerRequest(this, request, method, url, address);
  }

  Future<(HttpClientRequest, String)> _openServer(String method, Uri url) async {
    final first = await _connection.route(url);
    try {
      return (await _connect(method, first), first.address);
    } on Exception catch (_) {
      if (!_connection.hasAlternate) rethrow;
      await _connection.reportFailure(first.address);
      final second = await _connection.route(url);
      if (second.address == first.address) rethrow;
      return (await _connect(method, second), second.address);
    }
  }

  Future<HttpClientRequest> _connect(String method, ServerRoute route) async {
    final opening = _inner.openUrl(method, route.url);
    final HttpClientRequest request;
    if (_connection.hasAlternate) {
      request = await opening.timeout(_connectTimeout, onTimeout: () {
        opening.then((late) => late.abort(), onError: (_) {});
        throw const SocketException('Timed out connecting to the server');
      });
    } else {
      request = await opening;
    }
    for (final h in route.headers) {
      request.headers.set(h.name, h.value);
    }
    return request;
  }

  @override
  Future<HttpClientRequest> open(String method, String host, int port, String path) {
    final hashAt = path.indexOf('#');
    if (hashAt >= 0) path = path.substring(0, hashAt);
    final queryAt = path.indexOf('?');
    return openUrl(
      method,
      Uri(
        scheme: 'http',
        host: host,
        port: port,
        path: queryAt < 0 ? path : path.substring(0, queryAt),
        query: queryAt < 0 ? null : path.substring(queryAt + 1),
      ),
    );
  }

  @override
  Future<HttpClientRequest> get(String host, int port, String path) => open('GET', host, port, path);
  @override
  Future<HttpClientRequest> getUrl(Uri url) => openUrl('GET', url);
  @override
  Future<HttpClientRequest> post(String host, int port, String path) => open('POST', host, port, path);
  @override
  Future<HttpClientRequest> postUrl(Uri url) => openUrl('POST', url);
  @override
  Future<HttpClientRequest> put(String host, int port, String path) => open('PUT', host, port, path);
  @override
  Future<HttpClientRequest> putUrl(Uri url) => openUrl('PUT', url);
  @override
  Future<HttpClientRequest> delete(String host, int port, String path) => open('DELETE', host, port, path);
  @override
  Future<HttpClientRequest> deleteUrl(Uri url) => openUrl('DELETE', url);
  @override
  Future<HttpClientRequest> patch(String host, int port, String path) => open('PATCH', host, port, path);
  @override
  Future<HttpClientRequest> patchUrl(Uri url) => openUrl('PATCH', url);
  @override
  Future<HttpClientRequest> head(String host, int port, String path) => open('HEAD', host, port, path);
  @override
  Future<HttpClientRequest> headUrl(Uri url) => openUrl('HEAD', url);

  @override
  bool get autoUncompress => _inner.autoUncompress;
  @override
  set autoUncompress(bool value) => _inner.autoUncompress = value;
  @override
  Duration? get connectionTimeout => _inner.connectionTimeout;
  @override
  set connectionTimeout(Duration? value) => _inner.connectionTimeout = value;
  @override
  Duration get idleTimeout => _inner.idleTimeout;
  @override
  set idleTimeout(Duration value) => _inner.idleTimeout = value;
  @override
  int? get maxConnectionsPerHost => _inner.maxConnectionsPerHost;
  @override
  set maxConnectionsPerHost(int? value) => _inner.maxConnectionsPerHost = value;
  @override
  String? get userAgent => _inner.userAgent;
  @override
  set userAgent(String? value) => _inner.userAgent = value;

  @override
  void addCredentials(Uri url, String realm, HttpClientCredentials credentials) =>
      _inner.addCredentials(url, realm, credentials);
  @override
  void addProxyCredentials(String host, int port, String realm, HttpClientCredentials credentials) =>
      _inner.addProxyCredentials(host, port, realm, credentials);
  @override
  set authenticate(Future<bool> Function(Uri url, String scheme, String? realm)? f) => _inner.authenticate = f;
  @override
  set authenticateProxy(Future<bool> Function(String host, int port, String scheme, String? realm)? f) =>
      _inner.authenticateProxy = f;
  @override
  set badCertificateCallback(bool Function(X509Certificate cert, String host, int port)? callback) =>
      _inner.badCertificateCallback = callback;
  @override
  set connectionFactory(Future<ConnectionTask<Socket>> Function(Uri url, String? proxyHost, int? proxyPort)? f) =>
      _inner.connectionFactory = f;
  @override
  set findProxy(String Function(Uri url)? f) => _inner.findProxy = f;
  @override
  set keyLog(Function(String line)? callback) => _inner.keyLog = callback;
  @override
  void close({bool force = false}) => _inner.close(force: force);
}

bool sameOrigin(Uri a, Uri b) => a.scheme == b.scheme && a.host == b.host && a.port == b.port;

/// The same host moving from http to https on the default ports.
bool _isUpgrade(Uri from, Uri to) =>
    from.scheme == 'http' && to.scheme == 'https' && from.host == to.host && from.port == 80 && to.port == 443;

/// A request to the user's server. Redirects are followed here rather than by
/// dart:io, which would copy the custom headers and API key to the target.
class _ServerRequest implements HttpClientRequest {
  _ServerRequest(this._client, this._inner, this.method, this._url, this._address)
      : _custom = {for (final h in _client._connection.headers) h.name.toLowerCase()} {
    _inner.followRedirects = false;
  }

  final ServerHttpClient _client;
  HttpClientRequest _inner;

  /// The address as the app wrote it, before routing.
  final Uri _url;
  final String _address;
  final Set<String> _custom;
  bool _wroteBody = false;
  bool _aborted = false;

  @override
  final String method;
  @override
  bool followRedirects = true;
  @override
  int maxRedirects = 5;

  @override
  Future<HttpClientResponse> close() async {
    final HttpClientResponse response;
    try {
      response = await _inner.close();
    } on Exception catch (_) {
      final retry = await _onOtherAddress();
      if (retry == null) rethrow;
      return _follow(await retry.close());
    }
    return _follow(response);
  }

  /// The connection died with nothing received. A read can be repeated on the other
  /// address, if that is where the server is now.
  Future<HttpClientRequest?> _onOtherAddress() async {
    final connection = _client._connection;
    if (_aborted || _wroteBody || !connection.hasAlternate || (method != 'GET' && method != 'HEAD')) return null;
    await connection.reportFailure(_address);
    try {
      final route = await connection.route(_url);
      if (_aborted || route.address == _address) return null;
      final next = await _client._connect(method, route);
      _copyHeaders(_inner, next, sameOrigin: true);
      return _inner = next..followRedirects = false;
    } on Exception {
      return null;
    }
  }

  Future<HttpClientResponse> _follow(HttpClientResponse response) async {
    var hops = 0;
    while (followRedirects && response.isRedirect) {
      final location = response.headers.value(HttpHeaders.locationHeader);
      if (location == null) return response;
      if (hops++ >= maxRedirects) throw RedirectException('Redirect limit exceeded', response.redirects);
      final from = _inner.uri;
      final to = from.resolve(location);
      await response.drain<void>();
      final next = await _client._inner.openUrl(method == 'POST' ? 'GET' : method, to);
      next.followRedirects = false;
      _copyHeaders(_inner, next, sameOrigin: sameOrigin(from, to), upgrade: _isUpgrade(from, to));
      if (_aborted) next.abort();
      _inner = next;
      response = await next.close();
    }
    return response;
  }

  static const _perConnection = {'host', 'content-length', 'transfer-encoding'};
  static const _credentials = {'api-key', 'authorization', 'cookie', 'cookie2', 'proxy-authorization'};

  void _copyHeaders(HttpClientRequest from, HttpClientRequest to, {required bool sameOrigin, bool upgrade = false}) {
    // The names come as the caller wrote them.
    from.headers.forEach((original, values) {
      final name = original.toLowerCase();
      if (_perConnection.contains(name)) return;
      if (!sameOrigin && _custom.contains(name)) return;
      if (!sameOrigin && !upgrade && _credentials.contains(name)) return;
      to.headers.set(name, values);
    });
    to.contentLength = 0;
  }

  @override
  void abort([Object? exception, StackTrace? stackTrace]) {
    _aborted = true;
    _inner.abort(exception, stackTrace);
  }

  @override
  Uri get uri => _inner.uri;
  @override
  HttpHeaders get headers => _inner.headers;
  @override
  List<Cookie> get cookies => _inner.cookies;
  @override
  HttpConnectionInfo? get connectionInfo => _inner.connectionInfo;
  @override
  Future<HttpClientResponse> get done => _inner.done;
  @override
  bool get bufferOutput => _inner.bufferOutput;
  @override
  set bufferOutput(bool value) => _inner.bufferOutput = value;
  @override
  int get contentLength => _inner.contentLength;
  @override
  set contentLength(int value) => _inner.contentLength = value;
  @override
  bool get persistentConnection => _inner.persistentConnection;
  @override
  set persistentConnection(bool value) => _inner.persistentConnection = value;
  @override
  Encoding get encoding => _inner.encoding;
  @override
  set encoding(Encoding value) => _inner.encoding = value;

  @override
  void add(List<int> data) {
    _wroteBody = _wroteBody || data.isNotEmpty;
    _inner.add(data);
  }

  @override
  void addError(Object error, [StackTrace? stackTrace]) => _inner.addError(error, stackTrace);

  @override
  Future<void> addStream(Stream<List<int>> stream) => _inner.addStream(stream.map((chunk) {
        _wroteBody = _wroteBody || chunk.isNotEmpty;
        return chunk;
      }));

  @override
  Future<void> flush() => _inner.flush();

  @override
  void write(Object? object) {
    _wroteBody = true;
    _inner.write(object);
  }

  @override
  void writeAll(Iterable<dynamic> objects, [String separator = '']) {
    _wroteBody = true;
    _inner.writeAll(objects, separator);
  }

  @override
  void writeCharCode(int charCode) {
    _wroteBody = true;
    _inner.writeCharCode(charCode);
  }

  @override
  void writeln([Object? object = '']) {
    _wroteBody = true;
    _inner.writeln(object);
  }
}
