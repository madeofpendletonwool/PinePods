import AVFoundation
import XCTest
@testable import PlaybackSupport

final class VideoPictureTests: XCTestCase {
    func testTheNewestViewShowsTheVideo() {
        var stage = PictureStage<Int>()
        XCTAssertNil(stage.current)
        stage.add(1, visible: true)
        XCTAssertEqual(stage.current, 1)
        stage.add(2, visible: true)
        XCTAssertEqual(stage.current, 2)
        stage.remove(2)
        XCTAssertEqual(stage.current, 1)
        stage.remove(1)
        XCTAssertNil(stage.current)
    }

    func testNoViewShowsTheVideoInTheBackground() {
        var stage = PictureStage<Int>()
        stage.add(1, visible: true)
        stage.add(2, visible: true)
        stage.setVisible(false, 1)
        stage.setVisible(false, 2)
        XCTAssertNil(stage.current)
        stage.setVisible(true, 1)
        stage.setVisible(true, 2)
        XCTAssertEqual(stage.current, 2)
    }

    func testAViewMadeInTheBackgroundWaits() {
        var stage = PictureStage<Int>()
        stage.add(1, visible: false)
        XCTAssertNil(stage.current)
        stage.setVisible(true, 1)
        XCTAssertEqual(stage.current, 1)
        stage.setVisible(true, 9)
        XCTAssertEqual(stage.current, 1)
    }

    func testChapterImagesAreNotVideo() {
        func moving(_ type: AVMediaType, _ codec: String, enabled: Bool = true) -> Bool {
            VideoTracks.isMovingPicture(mediaType: type, isEnabled: enabled, codecs: [VideoTracks.fourCC(codec)])
        }
        XCTAssertTrue(moving(.video, "avc1"))
        XCTAssertTrue(moving(.video, "hvc1"))
        XCTAssertFalse(moving(.video, "avc1", enabled: false))
        XCTAssertFalse(moving(.video, "jpeg"))
        XCTAssertFalse(moving(.audio, "aac "))
        XCTAssertFalse(moving(.text, "text"))
    }

    func testTheTypeOfTheFileWinsOverTheServers() {
        XCTAssertEqual(ServerStreamLoader.contentType("audio/mpeg", known: "video/mp4"), "public.mpeg-4")
        XCTAssertEqual(ServerStreamLoader.contentType("audio/mpeg", known: nil), "public.mp3")
        XCTAssertEqual(ServerStreamLoader.contentType("application/octet-stream", known: nil), "public.mp3")
    }
}
