import UIKit
import Flutter

@available(iOS 13.0, *)
class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let windowScene = scene as? UIWindowScene else { return }

        window = UIWindow(windowScene: windowScene)

        // Create FlutterViewController with default engine
        let controller = FlutterViewController(project: nil, nibName: nil, bundle: nil)

        // Register all plugins with the engine
        GeneratedPluginRegistrant.register(with: controller.engine)

        // Register native audio player plugin
        if let registrar = controller.engine.registrar(forPlugin: "AudioPlayerPlugin") {
            AudioPlayerPlugin.register(with: registrar)
        }

        if let registrar = controller.engine.registrar(forPlugin: "DownloadsChannel") {
            DownloadsChannel.register(with: registrar)
        }

        // Register CarPlay Now Playing channel on this engine (critical - must be same engine as Flutter code)
        if let registrar = controller.engine.registrar(forPlugin: "CarPlayNowPlayingChannel") {
            CarPlayNowPlayingChannel.register(with: registrar)
            NSLog("[SceneDelegate] CarPlayNowPlayingChannel registered with main Flutter engine")
        }

        window?.rootViewController = controller
        window?.makeKeyAndVisible()
    }
}

/// What the download queue needs from iOS: how much room there is.
enum DownloadsChannel {
    static func register(with registrar: FlutterPluginRegistrar) {
        let channel = FlutterMethodChannel(name: "com.pinepods/downloads", binaryMessenger: registrar.messenger())
        channel.setMethodCallHandler { call, result in
            guard call.method == "space" else {
                result(FlutterMethodNotImplemented)
                return
            }
            let home = URL(fileURLWithPath: NSHomeDirectory())
            // Counts what iOS would clear out to make room for something the user asked for.
            let keys: Set<URLResourceKey> = [.volumeAvailableCapacityForImportantUsageKey, .volumeTotalCapacityKey]
            guard let values = try? home.resourceValues(forKeys: keys),
                  let free = values.volumeAvailableCapacityForImportantUsage,
                  let total = values.volumeTotalCapacity else {
                result(nil)
                return
            }
            result(["free": NSNumber(value: free), "total": NSNumber(value: Int64(total))])
        }
    }
}
