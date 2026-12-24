import Foundation

struct PlaybackIntent {
    /// Seconds after which an episode load that never finished counts as stuck.
    static let loadTimeout: TimeInterval = 30

    static let remotePlaybackRates: [Float] = [0.5, 0.75, 1, 1.25, 1.5, 1.75, 2]

    var nextRemotePlaybackRate: Float {
        Self.remotePlaybackRates.first { $0 > rate } ?? Self.remotePlaybackRates[0]
    }

    private(set) var rate: Float = 1
    private(set) var generation: UInt64 = 0
    private var requested = false
    private var interrupted = false
    private var loadedGeneration: UInt64?
    private var loadStartedAt: TimeInterval?
    private var startAttempt: UInt64 = 0

    var canPlay: Bool { requested && !interrupted }
    var canResumeLoadedEpisode: Bool { canPlay && loadedGeneration == generation }
    /// The current episode finished loading (including its start-position seek).
    var isLoaded: Bool { loadedGeneration == generation }

    mutating func completeLoad(generation: UInt64) {
        guard self.generation == generation else { return }
        loadedGeneration = generation
    }

    // An explicit play or episode load clears any interruption: iOS often never
    // sends an interruption-ended notification, which would leave play dead.
    mutating func beginEpisode(now: TimeInterval = Date().timeIntervalSince1970) -> UInt64 {
        generation &+= 1
        loadStartedAt = now
        requested = true
        interrupted = false
        return generation
    }

    mutating func play() {
        requested = true
        interrupted = false
    }
    mutating func pause() { requested = false }

    // An output sink disappeared (AirPods docked, CarPlay unplugged): pause and
    // clear any dangling interruption so the next play resumes cleanly.
    mutating func routeBecameUnavailable() {
        requested = false
        interrupted = false
    }

    /// Invariant: once the initial start-seek has completed (`isLoaded`),
    /// `PlaybackIntent` must never report `canPlay == true` while `AVPlayer` is `.paused`.
    func isConsistent(playerPaused: Bool) -> Bool {
        !(playerPaused && isLoaded && canPlay)
    }

    enum StartCheck { case settled, checkAgain, stopped }

    /// Long enough for AVPlayer to have reported back on the last play().
    static let startSettleTime: TimeInterval = 1

    /// Call with every AVPlayer.play(); the result tells `checkStart` which one it is for.
    mutating func startingPlayer() -> UInt64 {
        startAttempt &+= 1
        return startAttempt
    }

    /// Whether a player that reads paused after play() was stopped by the system, in which
    /// case the app has to show paused too.
    ///
    /// AVPlayer reports each pause() and play() back a little later. After switching episodes
    /// the report of the old one's pause() lands after the new one's play(), so for a moment
    /// the player reads paused although it is starting.
    func checkStart(attempt: UInt64, elapsed: TimeInterval, playerPaused: Bool,
                    pausedBySystem: Bool, itemReady: Bool) -> StartCheck {
        guard attempt == startAttempt, !isConsistent(playerPaused: playerPaused) else { return .settled }
        if pausedBySystem || (itemReady && elapsed >= Self.startSettleTime) { return .stopped }
        return .checkAgain
    }

    mutating func stop() {
        requested = false
        loadStartedAt = nil
        generation &+= 1
    }

    mutating func setRate(_ value: Float) {
        guard value.isFinite, value > 0 else { return }
        rate = value
    }

    mutating func interruptionBegan() { interrupted = true }

    mutating func interruptionEnded(shouldResume: Bool) -> Bool {
        let resume = interrupted && requested && shouldResume
        interrupted = false
        requested = resume
        return resume
    }

    /// The current episode started loading long ago and never finished (its
    /// start seek never completed), so play would otherwise wait on it forever.
    func loadStalled(now: TimeInterval = Date().timeIntervalSince1970) -> Bool {
        guard let started = loadStartedAt, !isLoaded else { return false }
        return now - started > Self.loadTimeout
    }

    func canStart(generation: UInt64) -> Bool {
        self.generation == generation && canPlay
    }

    /// Whether a play/pause toggle (a headset's single button) should pause.
    ///
    /// Goes by what the user asked for, not by what AVPlayer reports at that
    /// instant: while a stream buffers or stalls AVPlayer says it is waiting, not
    /// playing, and a toggle that went by that resumed instead of pausing.
    /// `transportActive` is AVPlayer playing or waiting to play. An unusable item
    /// (none loaded, or failed) always plays, which reloads it.
    func toggleShouldPause(transportActive: Bool, itemUsable: Bool) -> Bool {
        itemUsable && (canPlay || transportActive)
    }
}
