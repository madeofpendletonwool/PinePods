import XCTest
@testable import PlaybackSupport

final class PlaybackIntentTests: XCTestCase {
    func testPlayDuringLoadCannotResumeThePreviousEpisode() {
        var intent = PlaybackIntent()
        let first = intent.beginEpisode()
        intent.completeLoad(generation: first)
        XCTAssertTrue(intent.canResumeLoadedEpisode)
        let second = intent.beginEpisode()
        intent.play()
        XCTAssertFalse(intent.canResumeLoadedEpisode)
        intent.completeLoad(generation: first)
        XCTAssertFalse(intent.canResumeLoadedEpisode)
        intent.completeLoad(generation: second)
        XCTAssertTrue(intent.canResumeLoadedEpisode)
    }

    func testLoadedOnlyOnceTheCurrentEpisodeFinishesLoading() {
        var intent = PlaybackIntent()
        let first = intent.beginEpisode()
        XCTAssertFalse(intent.isLoaded)
        intent.completeLoad(generation: first)
        XCTAssertTrue(intent.isLoaded)
        intent.pause()
        XCTAssertTrue(intent.isLoaded)
        _ = intent.beginEpisode()
        intent.completeLoad(generation: first)
        XCTAssertFalse(intent.isLoaded)
    }

    func testLoadWhilePausedCanBeResumedExplicitly() {
        var intent = PlaybackIntent()
        let generation = intent.beginEpisode()
        intent.pause()
        intent.completeLoad(generation: generation)
        XCTAssertFalse(intent.canResumeLoadedEpisode)
        intent.play()
        XCTAssertTrue(intent.canResumeLoadedEpisode)
        intent.stop()
        intent.completeLoad(generation: generation)
        intent.play()
        XCTAssertFalse(intent.canResumeLoadedEpisode)
    }

    func testSpeedSurvivesPauseResumeAndEpisodeChanges() {
        var intent = PlaybackIntent()
        intent.setRate(1.75)
        XCTAssertFalse(intent.canPlay)
        _ = intent.beginEpisode()
        intent.pause()
        intent.play()
        _ = intent.beginEpisode()
        XCTAssertEqual(intent.rate, 1.75)
        XCTAssertTrue(intent.canPlay)
    }

    func testInterruptionResumesOnlyPreviouslyRequestedPlayback() {
        for playing in [false, true] {
            for shouldResume in [false, true] {
                var intent = PlaybackIntent()
                if playing { intent.play() }
                intent.interruptionBegan()
                XCTAssertFalse(intent.canPlay)
                XCTAssertEqual(intent.interruptionEnded(shouldResume: shouldResume), playing && shouldResume)
                XCTAssertEqual(intent.canPlay, playing && shouldResume)
            }
        }
    }

    func testExplicitPlayRecoversFromInterruptionThatNeverEnded() {
        var intent = PlaybackIntent()
        let generation = intent.beginEpisode()
        intent.completeLoad(generation: generation)
        intent.interruptionBegan()
        XCTAssertFalse(intent.canResumeLoadedEpisode)
        intent.play()
        XCTAssertTrue(intent.canResumeLoadedEpisode)

        intent.interruptionBegan()
        let next = intent.beginEpisode()
        intent.completeLoad(generation: next)
        XCTAssertTrue(intent.canResumeLoadedEpisode)
    }

    func testLoadThatNeverFinishesIsStalledAfterTimeout() {
        var intent = PlaybackIntent()
        XCTAssertFalse(intent.loadStalled(now: 1_000))
        let generation = intent.beginEpisode(now: 1_000)
        XCTAssertFalse(intent.loadStalled(now: 1_000 + PlaybackIntent.loadTimeout - 1))
        XCTAssertTrue(intent.loadStalled(now: 1_000 + PlaybackIntent.loadTimeout + 1))
        intent.completeLoad(generation: generation)
        XCTAssertFalse(intent.loadStalled(now: 5_000))
    }

    func testManualPauseDuringInterruptionCancelsAutomaticResume() {
        var intent = PlaybackIntent()
        intent.play()
        intent.interruptionBegan()
        intent.pause()
        XCTAssertFalse(intent.interruptionEnded(shouldResume: true))
    }

    func testLateLoadOrSeekCannotStartAfterPauseStopOrEpisodeChange() {
        var intent = PlaybackIntent()
        let first = intent.beginEpisode()
        intent.pause()
        XCTAssertFalse(intent.canStart(generation: first))
        intent.play()
        XCTAssertTrue(intent.canStart(generation: first))
        let second = intent.beginEpisode()
        XCTAssertFalse(intent.canStart(generation: first))
        XCTAssertTrue(intent.canStart(generation: second))
        intent.stop()
        intent.play()
        XCTAssertFalse(intent.canStart(generation: second))
    }

    func testTogglePausesWhileBufferingAfterPlayWasRequested() {
        var intent = PlaybackIntent()
        let generation = intent.beginEpisode()
        intent.completeLoad(generation: generation)
        // Stalled stream: AVPlayer is waiting, which still counts as active.
        XCTAssertTrue(intent.toggleShouldPause(transportActive: true, itemUsable: true))
        // Requested but AVPlayer momentarily reports paused (e.g. mid-seek).
        XCTAssertTrue(intent.toggleShouldPause(transportActive: false, itemUsable: true))
    }

    func testToggleResumesWhenPausedOrInterrupted() {
        var intent = PlaybackIntent()
        let generation = intent.beginEpisode()
        intent.completeLoad(generation: generation)
        intent.pause()
        XCTAssertFalse(intent.toggleShouldPause(transportActive: false, itemUsable: true))
        intent.play()
        intent.interruptionBegan()
        // iOS often never sends interruption-ended; the button must still resume.
        XCTAssertFalse(intent.toggleShouldPause(transportActive: false, itemUsable: true))
    }

    func testTogglePausesAudioThePlayerIsPlayingEvenWithoutARequest() {
        let intent = PlaybackIntent()
        XCTAssertTrue(intent.toggleShouldPause(transportActive: true, itemUsable: true))
    }

    func testToggleOnAnUnusableItemPlaysSoItReloads() {
        var intent = PlaybackIntent()
        _ = intent.beginEpisode()
        XCTAssertFalse(intent.toggleShouldPause(transportActive: true, itemUsable: false))
        XCTAssertFalse(intent.toggleShouldPause(transportActive: false, itemUsable: false))
    }

    func testRemoteSpeedCyclesFromTheSelectedRateEvenWhenPaused() {
        var intent = PlaybackIntent()
        for rate: Float in [1.25, 1.5, 1.75, 2, 0.5, 0.75, 1] {
            XCTAssertEqual(intent.nextRemotePlaybackRate, rate)
            intent.setRate(intent.nextRemotePlaybackRate)
            XCTAssertFalse(intent.canPlay)
        }
        intent.setRate(1.1)
        XCTAssertEqual(intent.nextRemotePlaybackRate, 1.25)
        intent.setRate(3)
        XCTAssertEqual(intent.nextRemotePlaybackRate, 0.5)
    }

    func testInvalidRatesDoNotReplaceUserPreference() {
        var intent = PlaybackIntent()
        intent.setRate(2)
        for invalid: Float in [0, -1, .infinity, .nan] {
            intent.setRate(invalid)
            XCTAssertEqual(intent.rate, 2)
        }
    }

    func testPlaybackStateInvariantAndRouteDisconnectConvergence() {
        var intent = PlaybackIntent()
        let generation = intent.beginEpisode()

        // While initial start-seek is still in flight (!isLoaded), AVPlayer
        // being paused is expected and consistent.
        XCTAssertTrue(intent.isConsistent(playerPaused: true))

        // Once loaded, canPlay == true while AVPlayer is paused is a split-brain violation.
        intent.completeLoad(generation: generation)
        XCTAssertFalse(intent.isConsistent(playerPaused: true))
        XCTAssertTrue(intent.isConsistent(playerPaused: false))

        // Route disconnect clears both play intent and any dangling interruption,
        // restoring consistency with a paused AVPlayer.
        intent.interruptionBegan()
        intent.routeBecameUnavailable()
        XCTAssertTrue(intent.isConsistent(playerPaused: true))
        XCTAssertFalse(intent.interruptionEnded(shouldResume: true))
    }

    /// The reading one turn after play() when an episode is started while another plays.
    func testLateReportOfThePreviousPauseDoesNotStopTheNewEpisode() {
        var intent = startedIntent()
        let attempt = intent.startingPlayer()
        func check(_ elapsed: TimeInterval, paused: Bool, ready: Bool) -> PlaybackIntent.StartCheck {
            intent.checkStart(attempt: attempt, elapsed: elapsed, playerPaused: paused,
                              pausedBySystem: false, itemReady: ready)
        }
        XCTAssertEqual(check(0.01, paused: true, ready: false), .checkAgain)
        XCTAssertEqual(check(0.01, paused: true, ready: true), .checkAgain)
        // Still loading, so it hasn't had the chance to start.
        XCTAssertEqual(check(5, paused: true, ready: false), .checkAgain)
        XCTAssertEqual(check(1, paused: false, ready: true), .settled)
    }

    func testPlayerStoppedBySystemEndsUpPaused() {
        var intent = startedIntent()
        let attempt = intent.startingPlayer()
        XCTAssertEqual(intent.checkStart(attempt: attempt, elapsed: 0.01, playerPaused: true,
                                         pausedBySystem: true, itemReady: true), .stopped)
        // Without a reason from AVPlayer: ready, yet still paused once it has settled.
        XCTAssertEqual(intent.checkStart(attempt: attempt, elapsed: 1, playerPaused: true,
                                         pausedBySystem: false, itemReady: true), .stopped)
        intent.pause()
        XCTAssertEqual(intent.checkStart(attempt: attempt, elapsed: 1, playerPaused: true,
                                         pausedBySystem: false, itemReady: true), .settled)
    }

    func testCheckForAnEarlierPlayIsIgnored() {
        var intent = startedIntent()
        let first = intent.startingPlayer()
        let second = intent.startingPlayer()
        XCTAssertEqual(intent.checkStart(attempt: first, elapsed: 1, playerPaused: true,
                                         pausedBySystem: false, itemReady: true), .settled)
        XCTAssertEqual(intent.checkStart(attempt: second, elapsed: 0, playerPaused: true,
                                         pausedBySystem: false, itemReady: true), .checkAgain)
    }

    private func startedIntent() -> PlaybackIntent {
        var intent = PlaybackIntent()
        intent.completeLoad(generation: intent.beginEpisode())
        return intent
    }
}
