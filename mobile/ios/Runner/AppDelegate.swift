import UIKit
import Flutter
import flutter_downloader
import AVFoundation
import MediaPlayer

@main
@objc class AppDelegate: FlutterAppDelegate {
    private let mainEngine = FlutterEngine(name: "PinePods", project: nil, allowHeadlessExecution: true)

    override func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
    ) -> Bool {
        // Register flutter_downloader callback
        FlutterDownloaderPlugin.setPluginRegistrantCallback(registerPlugins)

        // CRITICAL: Set up audio session and remote control events EARLY
        // This must happen before CarPlay connects for Now Playing to work
        setupAudioForCarPlay()

        // CarPlay can be the first scene, before UIKit creates a phone window.
        start(mainEngine)
        return super.application(application, didFinishLaunchingWithOptions: launchOptions)
    }

    func engineForWindow() -> FlutterEngine {
        guard mainEngine.viewController != nil else { return mainEngine }

        // An additional iPad window needs its own Flutter view controller and engine.
        let engine = FlutterEngine(name: "PinePods window")
        start(engine)
        return engine
    }

    private func start(_ engine: FlutterEngine) {
        engine.run()
        GeneratedPluginRegistrant.register(with: engine)
        if let registrar = engine.registrar(forPlugin: "AudioPlayerPlugin") {
            AudioPlayerPlugin.register(with: registrar)
        }
        if let registrar = engine.registrar(forPlugin: "CarPlayNowPlayingChannel") {
            CarPlayNowPlayingChannel.register(with: registrar)
        }
    }

    private func setupAudioForCarPlay() {
        do {
            let audioSession = AVAudioSession.sharedInstance()
            try audioSession.setCategory(.playback, mode: .spokenAudio, options: [.allowAirPlay, .allowBluetoothA2DP])
            try audioSession.setActive(true)
            NSLog("[AppDelegate] Audio session configured for CarPlay")
        } catch {
            NSLog("[AppDelegate] Failed to configure audio session: \(error)")
        }

        // Begin receiving remote control events - required for CarPlay Now Playing
        UIApplication.shared.beginReceivingRemoteControlEvents()
        NSLog("[AppDelegate] Remote control events enabled")

        // Set up placeholder now playing info so CarPlay recognizes us as an audio app
        var nowPlayingInfo = [String: Any]()
        nowPlayingInfo[MPMediaItemPropertyTitle] = "PinePods"
        nowPlayingInfo[MPMediaItemPropertyArtist] = "Podcast Player"
        nowPlayingInfo[MPNowPlayingInfoPropertyPlaybackRate] = 0.0
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nowPlayingInfo
        NSLog("[AppDelegate] Placeholder now playing info set")
    }
}

private func registerPlugins(registry: FlutterPluginRegistry) {
    if (!registry.hasPlugin("FlutterDownloaderPlugin")) {
        FlutterDownloaderPlugin.register(with: registry.registrar(forPlugin: "FlutterDownloaderPlugin")!)
    }
}
