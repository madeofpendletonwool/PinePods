import Foundation

/// How to reach the user's server, as worked out by the app's Dart side
/// (lib/services/network/server_connection.dart): its addresses, the one in use
/// and the custom headers. Held in memory only, since the headers are secrets.
final class ServerConnection {
    static let shared = ServerConnection()

    /// Posted when the address in use or the headers change.
    static let didChange = Notification.Name("PinepodsServerConnectionDidChange")

    struct Route {
        let url: URL
        let address: String
        let headers: [String: String]
    }

    /// Asks the app to look for another way to the server after an address failed.
    var onFailure: ((String) -> Void)?

    private let lock = NSLock()
    private var addresses: [URL] = []
    private var active: String?
    private var headers: [String: String] = [:]
    private var routed = false

    private lazy var session = URLSession(configuration: .ephemeral, delegate: RedirectGuard(), delegateQueue: nil)

    func configure(addresses: [String], active: String?, headers: [String: String], routed: Bool) {
        lock.lock()
        self.addresses = addresses.compactMap { URL(string: $0) }
        self.active = active
        self.headers = headers
        self.routed = routed
        lock.unlock()
        NotificationCenter.default.post(name: ServerConnection.didChange, object: self)
    }

    var activeAddress: String? {
        lock.lock()
        defer { lock.unlock() }
        return active
    }

    /// Whether `url` is on the user's server and needs its address or headers worked
    /// out. False when a plain request does, as with a single address and no headers.
    func handles(_ url: URL) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return routed && addresses.contains { ServerConnection.isUnder(url, $0) }
    }

    /// Nil when none of the server's addresses can be used at the moment.
    func route(_ url: URL) -> Route? {
        lock.lock()
        defer { lock.unlock() }
        guard let active = active, let base = addresses.first(where: { ServerConnection.isUnder(url, $0) }),
              var target = URLComponents(string: active),
              let source = URLComponents(url: url, resolvingAgainstBaseURL: true),
              let basePath = URLComponents(url: base, resolvingAgainstBaseURL: true)?.percentEncodedPath else { return nil }
        target.percentEncodedPath += String(source.percentEncodedPath.dropFirst(basePath.count))
        target.percentEncodedQuery = source.percentEncodedQuery
        guard let routedURL = target.url else { return nil }
        return Route(url: routedURL, address: active, headers: headers)
    }

    /// The contents of `url`, from the server if it is a server URL.
    func data(from url: URL, completion: @escaping (Data?, Error?) -> Void) {
        guard handles(url) else {
            URLSession.shared.dataTask(with: url) { data, _, error in completion(data, error) }.resume()
            return
        }
        guard let route = route(url) else {
            completion(nil, URLError(.cannotConnectToHost))
            return
        }
        session.dataTask(with: ServerConnection.request(for: route)) { data, _, error in completion(data, error) }.resume()
    }

    static func request(for route: Route) -> URLRequest {
        var request = URLRequest(url: route.url)
        for (name, value) in route.headers { request.setValue(value, forHTTPHeaderField: name) }
        return request
    }

    /// The request to make when `task` is redirected. URLSession repeats every header to
    /// the new location; the custom ones may only go to the origin they are for.
    static func redirected(_ task: URLSessionTask, to request: URLRequest) -> URLRequest {
        guard let original = task.originalRequest, let from = original.url, let to = request.url,
              !sameOrigin(from, to) else { return request }
        var stripped = request
        for name in (original.allHTTPHeaderFields ?? [:]).keys where !harmless.contains(name.lowercased()) {
            stripped.setValue(nil, forHTTPHeaderField: name)
        }
        return stripped
    }

    private static let harmless: Set<String> = ["accept", "accept-encoding", "range", "user-agent"]

    static func sameOrigin(_ a: URL, _ b: URL) -> Bool {
        a.scheme?.lowercased() == b.scheme?.lowercased() && a.host?.lowercased() == b.host?.lowercased() && port(a) == port(b)
    }

    private static func isUnder(_ url: URL, _ base: URL) -> Bool {
        guard sameOrigin(url, base) else { return false }
        return base.path.isEmpty || url.path == base.path || url.path.hasPrefix(base.path + "/")
    }

    private static func port(_ url: URL) -> Int {
        url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80)
    }
}

private final class RedirectGuard: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(ServerConnection.redirected(task, to: request))
    }
}
