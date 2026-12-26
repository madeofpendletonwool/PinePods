import Foundation
import Network

/// A small HTTP server on a loopback port that records what it is sent.
final class TestServer {
    struct Request {
        let path: String
        let headers: [String: String]
    }

    enum Reply {
        case file(Data)
        /// Promises the whole file but stops after some bytes of the body, until `hangUp`.
        case broken(Data, after: Int)
        case redirect(String)
        case status(Int)
    }

    private let listener: NWListener
    private let queue = DispatchQueue(label: "test-server")
    private let lock = NSLock()
    private var recorded: [Request] = []
    private var reply: Reply
    private var stalled: [NWConnection] = []

    var requests: [Request] { lock.withLock { recorded } }
    var address: String { "http://127.0.0.1:\(listener.port!.rawValue)" }
    func answer(_ reply: Reply) { lock.withLock { self.reply = reply } }

    init(_ reply: Reply) throws {
        self.reply = reply
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
        let ready = DispatchSemaphore(value: 0)
        listener.stateUpdateHandler = { if case .ready = $0 { ready.signal() } }
        listener.newConnectionHandler = { [weak self] connection in
            guard let self = self else { return }
            connection.start(queue: self.queue)
            self.read(connection, Data())
        }
        listener.start(queue: queue)
        _ = ready.wait(timeout: .now() + 5)
    }

    func stop() { listener.cancel() }

    /// Drop the connections that stopped partway.
    func hangUp() {
        lock.withLock { stalled.forEach { $0.cancel() }; stalled = [] }
    }

    private func read(_ connection: NWConnection, _ soFar: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 65536) { data, _, done, _ in
            let all = soFar + (data ?? Data())
            guard let end = all.range(of: Data("\r\n\r\n".utf8)) else {
                if !done { self.read(connection, all) }
                return
            }
            let lines = String(decoding: all[..<end.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
            var headers: [String: String] = [:]
            for line in lines.dropFirst() {
                let parts = line.split(separator: ":", maxSplits: 1)
                headers[parts[0].lowercased()] = parts.count > 1 ? parts[1].trimmingCharacters(in: .whitespaces) : ""
            }
            let request = Request(path: String(lines[0].split(separator: " ")[1]), headers: headers)
            let reply = self.lock.withLock { () -> Reply in
                self.recorded.append(request)
                return self.reply
            }
            self.send(reply, to: request, on: connection)
        }
    }

    private func send(_ reply: Reply, to request: Request, on connection: NWConnection) {
        var out: Data
        switch reply {
        case .status(let code):
            out = Data("HTTP/1.1 \(code) X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".utf8)
        case .redirect(let location):
            out = Data("HTTP/1.1 302 Found\r\nLocation: \(location)\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".utf8)
        case .file(let data), .broken(let data, _):
            var from = 0, to = data.count - 1
            if let range = request.headers["range"]?.dropFirst("bytes=".count).split(separator: "-", omittingEmptySubsequences: false) {
                from = Int(range[0]) ?? 0
                to = min(Int(range[1]) ?? to, to)
            }
            let body = data.subdata(in: from..<(to + 1))
            out = Data("""
            HTTP/1.1 206 Partial Content\r
            Content-Type: audio/x-wav\r
            Content-Range: bytes \(from)-\(to)/\(data.count)\r
            Content-Length: \(body.count)\r
            Connection: close\r
            \r

            """.utf8)
            if case .broken(_, let count) = reply, body.count > count {
                lock.withLock { stalled.append(connection) }
                connection.send(content: out + body.prefix(count), completion: .idempotent)
                return
            }
            out += body
        }
        connection.send(content: out, completion: .contentProcessed { _ in connection.cancel() })
    }
}
