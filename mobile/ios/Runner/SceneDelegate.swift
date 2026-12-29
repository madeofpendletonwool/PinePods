import UIKit
import Flutter
import UserNotifications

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

        AppBadge.register(with: controller.binaryMessenger)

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

/// The number on the app icon, for lib/services/inbox_badge.dart. iOS only shows one with
/// permission for badges, asked for when the user turns it on.
enum AppBadge {
    static func register(with messenger: FlutterBinaryMessenger) {
        FlutterMethodChannel(name: "com.pinepods/app_badge", binaryMessenger: messenger).setMethodCallHandler { call, result in
            switch call.method {
            case "request":
                UNUserNotificationCenter.current().requestAuthorization(options: [.badge]) { granted, _ in
                    DispatchQueue.main.async { result(granted) }
                }
            case "set":
                show(call.arguments as? Int ?? 0)
                result(nil)
            default:
                result(FlutterMethodNotImplemented)
            }
        }
    }

    private static func show(_ count: Int) {
        if #available(iOS 16.0, *) {
            UNUserNotificationCenter.current().setBadgeCount(count)
        } else {
            UIApplication.shared.applicationIconBadgeNumber = count
        }
    }
}
