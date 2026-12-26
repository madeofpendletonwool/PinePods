import AVFoundation
import XCTest
@testable import PlaybackSupport

final class ServerConnectionTests: XCTestCase {
    private let secret = ["CF-Access-Client-Secret": "hunter2"]

    /// Eight seconds of 8 kHz mono 16-bit PCM.
    private func wav(seconds: Int = 8) -> Data {
        let bytes = seconds * 16000
        func le32(_ v: Int) -> Data { withUnsafeBytes(of: UInt32(v).littleEndian) { Data($0) } }
        func le16(_ v: Int) -> Data { withUnsafeBytes(of: UInt16(v).littleEndian) { Data($0) } }
        var data = Data("RIFF".utf8) + le32(36 + bytes) + Data("WAVEfmt ".utf8) + le32(16) + le16(1) + le16(1)
        data += le32(8000) + le32(16000) + le16(2) + le16(16) + Data("data".utf8) + le32(bytes)
        return data + Data((0..<bytes).map { UInt8(truncatingIfNeeded: $0 / 7) })
    }

    private func connection(_ addresses: [String], active: String?, headers: [String: String] = [:]) -> ServerConnection {
        let connection = ServerConnection()
        connection.configure(addresses: addresses, active: active, headers: headers, routed: true)
        return connection
    }

    func testOnlyTheServersOwnURLsAreRouted() {
        let c = connection(["https://pods.example.com/app", "http://192.168.1.5:8040"], active: "http://192.168.1.5:8040")
        XCTAssertTrue(c.handles(URL(string: "https://pods.example.com/app/api/x")!))
        XCTAssertTrue(c.handles(URL(string: "https://PODS.example.com:443/app/api/x")!))
        for other in ["https://pods.example.com/application", "http://pods.example.com/app/api", "https://pods.example.com:8443/app/api",
                      "https://pods.example.com.evil.net/app/api", "https://pods.example.com@evil.net/app/api",
                      "https://cdn.example.com/app/api", "http://192.168.1.5/api", "file:///app/api"] {
            XCTAssertFalse(c.handles(URL(string: other)!), other)
        }
    }

    func testARouteKeepsPathAndQueryAsWritten() {
        let c = connection(["https://pods.example.com/app", "http://192.168.1.5:8040"], active: "http://192.168.1.5:8040", headers: secret)
        let route = c.route(URL(string: "https://pods.example.com/app/api/data/stream/5?api_key=a%2Bb&x=%20y")!)
        XCTAssertEqual(route?.url.absoluteString, "http://192.168.1.5:8040/api/data/stream/5?api_key=a%2Bb&x=%20y")
        XCTAssertEqual(route?.headers, secret)
    }

    func testNoRouteWhileNoAddressMayBeUsed() {
        XCTAssertNil(connection(["https://a.example", "http://10.0.0.2"], active: nil).route(URL(string: "https://a.example/x")!))
    }

    func testARedirectToAnotherOriginGetsNoCustomHeaders() throws {
        let other = try TestServer(.file(Data("art".utf8)))
        let server = try TestServer(.redirect("\(other.address)/art.jpg"))
        let c = connection([server.address], active: server.address, headers: secret)
        let done = expectation(description: "loaded")
        c.data(from: URL(string: "\(server.address)/api/art")!) { data, _ in
            XCTAssertEqual(data, Data("art".utf8))
            done.fulfill()
        }
        wait(for: [done], timeout: 10)
        XCTAssertEqual(server.requests.first?.headers["cf-access-client-secret"], "hunter2")
        XCTAssertEqual(other.requests.count, 1)
        XCTAssertNil(other.requests.first?.headers["cf-access-client-secret"])
    }

    func testOtherHostsNeverGetTheHeaders() throws {
        let host = try TestServer(.file(Data("art".utf8)))
        let c = connection(["https://pods.example.com"], active: "https://pods.example.com", headers: secret)
        let done = expectation(description: "loaded")
        c.data(from: URL(string: "\(host.address)/art.jpg")!) { _, _ in done.fulfill() }
        wait(for: [done], timeout: 10)
        XCTAssertNil(host.requests.first?.headers["cf-access-client-secret"])
    }

    // MARK: - Streams

    private func loader(_ connection: ServerConnection, _ address: String) -> ServerStreamLoader {
        ServerStreamLoader(url: URL(string: "\(address)/api/data/stream/5?api_key=k")!, userAgent: "Test",
                           connection: connection, retryDelay: { _ in 0.05 })
    }

    /// Decodes the whole asset, so every byte has gone through the loader.
    private func samples(of asset: AVURLAsset, started: () -> Void = {}) async throws -> Data {
        let track = try await asset.loadTracks(withMediaType: .audio)[0]
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [AVFormatIDKey: kAudioFormatLinearPCM])
        reader.add(output)
        XCTAssertTrue(reader.startReading())
        var bytes = Data()
        while let buffer = output.copyNextSampleBuffer() {
            guard let block = CMSampleBufferGetDataBuffer(buffer) else { continue }
            var chunk = Data(count: CMBlockBufferGetDataLength(block))
            _ = chunk.withUnsafeMutableBytes {
                CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: $0.count, destination: $0.baseAddress!)
            }
            if bytes.isEmpty { started() }
            bytes += chunk
        }
        XCTAssertEqual(reader.status, .completed)
        return bytes
    }

    func testAStreamCarriesTheHeadersOnEveryRequest() async throws {
        let server = try TestServer(.file(wav()))
        let stream = loader(connection([server.address], active: server.address, headers: secret), server.address)
        let asset = stream.makeAsset()
        let duration = try await asset.load(.duration)
        XCTAssertEqual(duration.seconds, 8, accuracy: 0.1)
        XCTAssertFalse(server.requests.isEmpty)
        XCTAssertTrue(server.requests.allSatisfy { $0.headers["cf-access-client-secret"] == "hunter2" })
        stream.invalidate()
    }

    func testAStreamRedirectedElsewhereLeavesTheHeadersBehind() async throws {
        let other = try TestServer(.file(wav()))
        let server = try TestServer(.redirect("\(other.address)/episode.wav"))
        let stream = loader(connection([server.address], active: server.address, headers: secret), server.address)
        let duration = try await stream.makeAsset().load(.duration)
        XCTAssertEqual(duration.seconds, 8, accuracy: 0.1)
        XCTAssertFalse(other.requests.isEmpty)
        XCTAssertTrue(other.requests.allSatisfy { $0.headers["cf-access-client-secret"] == nil })
        stream.invalidate()
    }

    func testAStreamCarriesOnAtTheOtherAddress() async throws {
        let file = wav(seconds: 60)
        let home = try TestServer(.broken(file, after: 500_000))
        let away = try TestServer(.file(file))
        let addresses = [home.address, away.address]
        let c = connection(addresses, active: home.address)
        c.onFailure = { [secret] failed in
            XCTAssertEqual(failed, addresses[0])
            c.configure(addresses: addresses, active: addresses[1], headers: secret, routed: true)
        }
        let stream = loader(c, home.address)
        // Hang up once some audio has arrived, or there is nothing to carry on from.
        let decoded = try await samples(of: stream.makeAsset()) {
            home.answer(.status(503))
            home.hangUp()
        }
        XCTAssertEqual(decoded, file.dropFirst(44))
        XCTAssertFalse(away.requests.isEmpty)
        XCTAssertTrue(away.requests.allSatisfy { $0.headers["range"]?.hasPrefix("bytes=0-") == false })
        stream.invalidate()
    }

    func testAStreamFailsWhenNothingAnswers() async throws {
        let server = try TestServer(.status(404))
        let stream = loader(connection([server.address], active: server.address), server.address)
        do {
            _ = try await stream.makeAsset().load(.duration)
            XCTFail("Expected an error")
        } catch {}
        stream.invalidate()
    }
}
