import AVFoundation
import Foundation
import UniformTypeIdentifiers

/// Loads a stream from the user's server for AVPlayer.
///
/// AVPlayer can neither keep custom headers from following a redirect nor carry on at
/// another address when the network changes, so for these streams it asks this loader
/// for the bytes. Every request looks up the address in use, and one that breaks is
/// continued from the byte it had reached.
final class ServerStreamLoader: NSObject, AVAssetResourceLoaderDelegate {
    /// Retries without any progress before the stream counts as failed (about 20 seconds).
    static let maxAttempts = 8

    private final class Load {
        let request: AVAssetResourceLoadingRequest
        var task: URLSessionDataTask?
        var address: String?
        var attempts = 0
        var skip: Int64 = 0
        var restarting = false

        init(_ request: AVAssetResourceLoadingRequest) { self.request = request }
    }

    private let url: URL
    private let userAgent: String
    private let mimeType: String?
    private let connection: ServerConnection
    private let retryDelay: (Int) -> TimeInterval
    private let queue = DispatchQueue(label: "com.pinepods.server-stream")
    private var loads: [Load] = []
    private var observer: NSObjectProtocol?
    private var invalidated = false

    private lazy var session: URLSession = {
        let callbacks = OperationQueue()
        callbacks.underlyingQueue = queue
        callbacks.maxConcurrentOperationCount = 1
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 20
        return URLSession(configuration: configuration, delegate: SessionDelegate(self), delegateQueue: callbacks)
    }()

    /// `mimeType` is what the file is known to be, for a server that calls it something else.
    init(url: URL, userAgent: String, mimeType: String? = nil, connection: ServerConnection = .shared,
         retryDelay: @escaping (Int) -> TimeInterval = { min(Double($0) - 1, 5) }) {
        self.url = url
        self.userAgent = userAgent
        self.mimeType = mimeType
        self.connection = connection
        self.retryDelay = retryDelay
        super.init()
        observer = NotificationCenter.default.addObserver(
            forName: ServerConnection.didChange, object: connection, queue: nil) { [weak self] _ in
            guard let self = self else { return }
            self.queue.async { self.addressChanged() }
        }
    }

    /// An asset that loads through this object, which the caller has to keep.
    func makeAsset() -> AVURLAsset {
        var parts = URLComponents(url: url, resolvingAgainstBaseURL: true)!
        parts.scheme = "pinepods-" + (url.scheme ?? "https")
        let asset = AVURLAsset(url: parts.url!)
        asset.resourceLoader.setDelegate(self, queue: queue)
        return asset
    }

    /// Stop loading. The object can't be used afterwards.
    func invalidate() {
        if let observer = observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
        queue.async {
            self.invalidated = true
            self.loads.removeAll()
            self.session.invalidateAndCancel()
        }
    }

    // MARK: - AVAssetResourceLoaderDelegate

    func resourceLoader(_ resourceLoader: AVAssetResourceLoader,
                        shouldWaitForLoadingOfRequestedResource loadingRequest: AVAssetResourceLoadingRequest) -> Bool {
        guard !invalidated else { return false }
        let load = Load(loadingRequest)
        loads.append(load)
        start(load)
        return true
    }

    func resourceLoader(_ resourceLoader: AVAssetResourceLoader, didCancel loadingRequest: AVAssetResourceLoadingRequest) {
        guard let index = loads.firstIndex(where: { $0.request === loadingRequest }) else { return }
        loads.remove(at: index).task?.cancel()
    }

    // MARK: - Loading

    private func start(_ load: Load) {
        guard loads.contains(where: { $0 === load }) else { return }
        guard let route = connection.route(url) else {
            retry(load, after: URLError(.cannotConnectToHost))
            return
        }
        var request = ServerConnection.request(for: route)
        request.setValue(userAgent, forHTTPHeaderField: "User-Agent")
        request.setValue("audio/*,*/*;q=0.9", forHTTPHeaderField: "Accept")
        if let data = load.request.dataRequest {
            let end = data.requestsAllDataToEndOfResource ? "" : String(data.requestedOffset + Int64(data.requestedLength) - 1)
            request.setValue("bytes=\(data.currentOffset)-\(end)", forHTTPHeaderField: "Range")
        } else {
            request.setValue("bytes=0-1", forHTTPHeaderField: "Range")
        }
        load.address = route.address
        load.skip = 0
        let task = session.dataTask(with: request)
        load.task = task
        task.resume()
    }

    private func retry(_ load: Load, after error: Error) {
        load.task = nil
        load.attempts += 1
        guard load.attempts <= ServerStreamLoader.maxAttempts else {
            finish(load, error: error)
            return
        }
        if let address = load.address { connection.onFailure?(address) }
        queue.asyncAfter(deadline: .now() + retryDelay(load.attempts)) { [weak self] in self?.start(load) }
    }

    private func finish(_ load: Load, error: Error? = nil) {
        guard let index = loads.firstIndex(where: { $0 === load }) else { return }
        loads.remove(at: index)
        if let error = error { load.request.finishLoading(with: error) } else { load.request.finishLoading() }
    }

    /// Move running requests over at once rather than waiting for the old address to
    /// time out.
    private func addressChanged() {
        guard let active = connection.activeAddress else { return }
        for load in loads where load.task != nil && load.address != active {
            load.restarting = true
            load.task?.cancel()
        }
    }

    private func load(for task: URLSessionTask) -> Load? { loads.first { $0.task === task } }

    fileprivate func received(_ response: URLResponse, for task: URLSessionTask) -> Bool {
        guard let load = load(for: task), let http = response as? HTTPURLResponse else { return false }
        guard http.statusCode == 200 || http.statusCode == 206 else {
            // An access proxy or the server in front may only be down for a moment.
            if [502, 503, 504].contains(http.statusCode) {
                retry(load, after: URLError(.badServerResponse))
            } else {
                finish(load, error: URLError(http.statusCode == 404 ? .fileDoesNotExist : .badServerResponse))
            }
            return false
        }

        let partial = http.statusCode == 206
        if let info = load.request.contentInformationRequest {
            let total = partial
                ? http.value(forHTTPHeaderField: "Content-Range")?.split(separator: "/").last.flatMap { Int64($0) }
                : (http.expectedContentLength >= 0 ? http.expectedContentLength : nil)
            info.contentLength = total ?? 0
            info.isByteRangeAccessSupported = partial || http.value(forHTTPHeaderField: "Accept-Ranges") == "bytes"
            info.contentType = ServerStreamLoader.contentType(http.mimeType, known: mimeType)
        }
        // A server that ignores Range sends the file from the start.
        if !partial { load.skip = load.request.dataRequest?.currentOffset ?? 0 }
        return true
    }

    static func contentType(_ served: String?, known: String? = nil) -> String {
        if let mimeType = known ?? served, let type = UTType(mimeType: mimeType), type.conforms(to: .audiovisualContent) {
            return type.identifier
        }
        return UTType.mp3.identifier
    }

    fileprivate func received(_ data: Data, for task: URLSessionTask) {
        guard let load = load(for: task) else { return }
        guard let dataRequest = load.request.dataRequest else {
            task.cancel()
            finish(load)
            return
        }
        var data = data
        if load.skip > 0 {
            let dropped = min(load.skip, Int64(data.count))
            data = data.dropFirst(Int(dropped))
            load.skip -= dropped
        }
        if !dataRequest.requestsAllDataToEndOfResource {
            let left = dataRequest.requestedOffset + Int64(dataRequest.requestedLength) - dataRequest.currentOffset
            data = data.prefix(Int(max(0, left)))
        }
        guard !data.isEmpty else { return }
        load.attempts = 0
        dataRequest.respond(with: Data(data))
        if !dataRequest.requestsAllDataToEndOfResource,
           dataRequest.currentOffset >= dataRequest.requestedOffset + Int64(dataRequest.requestedLength) {
            task.cancel()
            finish(load)
        }
    }

    fileprivate func completed(_ task: URLSessionTask, error: Error?) {
        guard let load = load(for: task) else { return }
        if load.restarting {
            load.restarting = false
            load.task = nil
            start(load)
        } else if let error = error {
            retry(load, after: error)
        } else {
            finish(load)
        }
    }
}

/// URLSession keeps its delegate alive; this keeps it from doing so to the loader.
private final class SessionDelegate: NSObject, URLSessionDataDelegate {
    weak var loader: ServerStreamLoader?

    init(_ loader: ServerStreamLoader) { self.loader = loader }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(ServerConnection.redirected(task, to: request))
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        completionHandler(loader?.received(response, for: dataTask) == true ? .allow : .cancel)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        loader?.received(data, for: dataTask)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        loader?.completed(task, error: error)
    }
}
