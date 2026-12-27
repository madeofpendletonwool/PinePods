import AVKit
import Flutter
import UIKit

/// The system's AirPlay button without a picture, to lie over a row Flutter draws.
final class RoutePickerFactory: NSObject, FlutterPlatformViewFactory {
    static let viewType = "com.pinepods/route_picker"

    func create(withFrame frame: CGRect, viewIdentifier viewId: Int64, arguments args: Any?) -> FlutterPlatformView {
        RoutePicker(frame: frame)
    }
}

private final class RoutePicker: NSObject, FlutterPlatformView {
    private let picker: AVRoutePickerView

    init(frame: CGRect) {
        picker = AVRoutePickerView(frame: frame)
        picker.tintColor = .clear
        picker.activeTintColor = .clear
        super.init()
    }

    func view() -> UIView { picker }
}
