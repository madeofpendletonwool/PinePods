import AVFoundation
import Foundation

/// Which of the views showing the video has the player. A player draws in one place at a
/// time, and in none while the app is off screen: a player still attached to a view then
/// is paused by iOS, and would go on decoding video nobody sees.
struct PictureStage<ID: Equatable> {
    private var views: [(id: ID, visible: Bool)] = []

    /// The newest view on screen, such as the full screen one above the player.
    var current: ID? { views.last { $0.visible }?.id }

    mutating func add(_ id: ID, visible: Bool) {
        remove(id)
        views.append((id: id, visible: visible))
    }

    mutating func remove(_ id: ID) { views.removeAll { $0.id == id } }

    mutating func setVisible(_ visible: Bool, _ id: ID) {
        guard let index = views.firstIndex(where: { $0.id == id }) else { return }
        views[index].visible = visible
    }
}

enum VideoTracks {
    /// Chapter images are stored as a video track too, made of still pictures.
    private static let stillImages: Set<FourCharCode> = [
        fourCC("jpeg"), fourCC("png "), fourCC("mjpa"), fourCC("mjpb"),
    ]

    static func isMovingPicture(mediaType: AVMediaType, isEnabled: Bool, codecs: [FourCharCode]) -> Bool {
        mediaType == .video && isEnabled && !codecs.contains { stillImages.contains($0) }
    }

    static func isMovingPicture(_ track: AVAssetTrack) -> Bool {
        isMovingPicture(
            mediaType: track.mediaType,
            isEnabled: track.isEnabled,
            codecs: (track.formatDescriptions as? [CMFormatDescription] ?? []).map(CMFormatDescriptionGetMediaSubType)
        )
    }

    static func fourCC(_ code: String) -> FourCharCode {
        code.utf8.reduce(0) { $0 << 8 | FourCharCode($1) }
    }
}
