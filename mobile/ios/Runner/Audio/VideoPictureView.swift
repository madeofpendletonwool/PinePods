import AVFoundation
import Flutter
import UIKit

/// Shows the video of the app's player inside Flutter.
final class VideoPictureFactory: NSObject, FlutterPlatformViewFactory {
    static let viewType = "com.pinepods/video"

    /// The app's one player, which is replaced after a media services reset.
    var player: AVPlayer? {
        didSet {
            // So that iOS does not pause it between leaving the app and detaching.
            player?.audiovisualBackgroundPlaybackPolicy = .continuesIfPossible
            update()
        }
    }

    private var stage = PictureStage<Int64>()
    private let views = NSMapTable<NSNumber, PictureView>.strongToWeakObjects()

    override init() {
        super.init()
        // Scenes rather than the app: with CarPlay connected the app stays in the
        // foreground when the phone is locked.
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(sceneLeft), name: UIScene.didEnterBackgroundNotification, object: nil)
        center.addObserver(self, selector: #selector(sceneReturned), name: UIScene.willEnterForegroundNotification, object: nil)
    }

    func create(withFrame frame: CGRect, viewIdentifier viewId: Int64, arguments args: Any?) -> FlutterPlatformView {
        let view = PictureView(frame: frame)
        views.setObject(view, forKey: NSNumber(value: viewId))
        stage.add(viewId, visible: false)
        view.onWindowChanged = { [weak self, weak view] in
            guard let scene = view?.window?.windowScene else { return }
            self?.stage.setVisible(scene.activationState != .background, viewId)
            self?.update()
        }
        return PlatformView(view) { [weak self] in
            self?.stage.remove(viewId)
            self?.views.removeObject(forKey: NSNumber(value: viewId))
            self?.update()
        }
    }

    @objc private func sceneLeft(_ notification: Notification) { setVisible(false, in: notification.object) }

    @objc private func sceneReturned(_ notification: Notification) { setVisible(true, in: notification.object) }

    private func setVisible(_ visible: Bool, in scene: Any?) {
        guard let scene = scene as? UIWindowScene else { return }
        for case let id as NSNumber in views.keyEnumerator() where views.object(forKey: id)?.window?.windowScene === scene {
            stage.setVisible(visible, id.int64Value)
        }
        update()
    }

    private func update() {
        let current = stage.current
        for case let id as NSNumber in views.keyEnumerator() {
            guard let layer = views.object(forKey: id)?.playerLayer else { continue }
            let wanted = id.int64Value == current ? player : nil
            if layer.player !== wanted { layer.player = wanted }
        }
    }
}

/// Tells when the phone is next turned.
final class TurnWatcher {
    private var waiting: ((Bool) -> Void)?
    private var observer: NSObjectProtocol?

    /// Calls back with true once the phone is turned, or false when asked again before that.
    func next(_ callback: @escaping (Bool) -> Void) {
        finish(false)
        waiting = callback
        UIDevice.current.beginGeneratingDeviceOrientationNotifications()
        var last = UIDevice.current.orientation
        observer = NotificationCenter.default.addObserver(
            forName: UIDevice.orientationDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            // Lying flat is not a turn, and the first reading only says how it is held.
            let now = UIDevice.current.orientation
            guard now.isValidInterfaceOrientation, now != last else { return }
            let known = last.isValidInterfaceOrientation
            last = now
            if known { self?.finish(true) }
        }
    }

    private func finish(_ turned: Bool) {
        guard let callback = waiting else { return }
        waiting = nil
        if let observer = observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
        UIDevice.current.endGeneratingDeviceOrientationNotifications()
        callback(turned)
    }
}

private final class PictureView: UIView {
    var onWindowChanged: (() -> Void)?

    override class var layerClass: AnyClass { AVPlayerLayer.self }
    var playerLayer: AVPlayerLayer { layer as! AVPlayerLayer }

    override init(frame: CGRect) {
        super.init(frame: frame)
        playerLayer.videoGravity = .resizeAspect
        isUserInteractionEnabled = false
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        onWindowChanged?()
    }
}

private final class PlatformView: NSObject, FlutterPlatformView {
    private let content: PictureView
    private let onDispose: () -> Void

    init(_ content: PictureView, onDispose: @escaping () -> Void) {
        self.content = content
        self.onDispose = onDispose
    }

    func view() -> UIView { content }

    deinit {
        content.playerLayer.player = nil
        onDispose()
    }
}
