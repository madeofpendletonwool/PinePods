import AVFoundation
import Flutter

/// Plays one stretch of an episode by itself: the player, its position and the lock screen know
/// nothing of it.
final class ClipPreview {
    private let channel: FlutterMethodChannel
    private var player: AVPlayer?
    private var loader: ServerStreamLoader?
    private var ticks: Any?
    private var observers: [Any] = []

    init(messenger: FlutterBinaryMessenger) {
        channel = FlutterMethodChannel(name: "com.pinepods/clip_preview", binaryMessenger: messenger)
        channel.setMethodCallHandler { [weak self] call, result in
            switch call.method {
            case "play":
                guard let args = call.arguments as? [String: Any], let address = args["url"] as? String,
                      let start = args["start"] as? Double, let end = args["end"] as? Double else {
                    result(FlutterError(code: "INVALID_ARGUMENT", message: "url, start and end are needed", details: nil))
                    return
                }
                self?.play(address, isLocal: args["isLocal"] as? Bool ?? false, mimeType: args["mimeType"] as? String,
                           start: start, end: end)
                result(nil)
            case "stop":
                self?.stop()
                result(nil)
            default:
                result(FlutterMethodNotImplemented)
            }
        }
    }

    private func play(_ address: String, isLocal: Bool, mimeType: String?, start: Double, end: Double) {
        stop()
        let url: URL? = isLocal ? URL(fileURLWithPath: address) : URL(string: address)
        guard let url = url else {
            channel.invokeMethod("failed", arguments: nil)
            return
        }
        let userAgent = "PinePods/1.0 (iOS; Podcast Client)"
        let asset: AVURLAsset
        if !isLocal && ServerConnection.shared.handles(url) {
            let loader = ServerStreamLoader(url: url, userAgent: userAgent, mimeType: mimeType)
            self.loader = loader
            asset = loader.makeAsset()
        } else {
            var options: [String: Any] = isLocal ? [:] : ["AVURLAssetHTTPHeaderFieldsKey": ["User-Agent": userAgent]]
            // The server calls every download an MP3, and AVPlayer believes it.
            if let mimeType = mimeType {
                if #available(iOS 17.0, *) {
                    options[AVURLAssetOverrideMIMETypeKey] = mimeType
                } else {
                    options["AVURLAssetOutOfBandMIMETypeKey"] = mimeType
                }
            }
            asset = AVURLAsset(url: url, options: options.isEmpty ? nil : options)
        }
        let session = AVAudioSession.sharedInstance()
        // Setting it again would undo the player's own options.
        if session.category != .playback { try? session.setCategory(.playback) }
        try? session.setActive(true)

        let item = AVPlayerItem(asset: asset)
        item.forwardPlaybackEndTime = CMTime(seconds: end, preferredTimescale: 600)
        let player = AVPlayer(playerItem: item)
        self.player = player
        ticks = player.addPeriodicTimeObserver(forInterval: CMTime(value: 1, timescale: 10), queue: .main) { [weak self] time in
            if time.seconds >= start - 1 { self?.channel.invokeMethod("position", arguments: time.seconds) }
        }
        observers = [
            NotificationCenter.default.addObserver(forName: .AVPlayerItemDidPlayToEndTime, object: item, queue: .main) { [weak self] _ in
                self?.finish("ended")
            },
            NotificationCenter.default.addObserver(forName: .AVPlayerItemFailedToPlayToEndTime, object: item, queue: .main) { [weak self] _ in
                self?.finish("failed")
            },
            NotificationCenter.default.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
                let type = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
                if type == AVAudioSession.InterruptionType.began.rawValue { self?.finish("interrupted") }
            },
            NotificationCenter.default.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] note in
                let reason = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
                if reason == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue { self?.finish("interrupted") }
            },
            item.observe(\.status) { [weak self] item, _ in
                if item.status == .failed { DispatchQueue.main.async { self?.finish("failed") } }
            },
        ]
        player.seek(to: CMTime(seconds: start, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
        player.play()
    }

    private func finish(_ event: String) {
        guard player != nil else { return }
        stop()
        channel.invokeMethod(event, arguments: nil)
    }

    private func stop() {
        if let ticks = ticks { player?.removeTimeObserver(ticks) }
        ticks = nil
        observers.forEach { if let kept = $0 as? NSKeyValueObservation { kept.invalidate() } else { NotificationCenter.default.removeObserver($0) } }
        observers = []
        player?.pause()
        player = nil
        loader?.invalidate()
        loader = nil
    }
}
