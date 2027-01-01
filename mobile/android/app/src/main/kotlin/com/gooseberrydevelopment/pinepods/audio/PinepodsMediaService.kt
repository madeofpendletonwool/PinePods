package com.gooseberrydevelopment.pinepods.audio

import android.app.Notification
import android.app.PendingIntent
import android.content.Intent
import android.media.audiofx.LoudnessEnhancer
import android.net.Uri
import java.io.File
import android.os.Binder
import android.os.Handler
import android.os.SystemClock
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.support.v4.media.session.MediaSessionCompat
import android.util.Log
import android.view.Surface
import androidx.core.app.NotificationCompat
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.util.UnstableApi
import androidx.media3.database.StandaloneDatabaseProvider
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSourceBitmapLoader
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.cache.CacheDataSource
import androidx.media3.datasource.cache.LeastRecentlyUsedCacheEvictor
import androidx.media3.datasource.cache.SimpleCache
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.upstream.DefaultAllocator
import androidx.media3.session.CacheBitmapLoader
import androidx.media3.session.CommandButton
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import com.gooseberrydevelopment.pinepods.MainActivity
import com.gooseberrydevelopment.pinepods.R
import com.gooseberrydevelopment.pinepods.network.ServerRetryPolicy
import com.gooseberrydevelopment.pinepods.network.ServerRoutingDataSource
import com.gooseberrydevelopment.pinepods.widget.PlayerWidget
import java.util.concurrent.Executors
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.guava.future
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

class PinepodsMediaService : MediaLibraryService() {
    private var mediaSession: MediaLibrarySession? = null
    private val serviceScope = CoroutineScope(Dispatchers.Main)
    private var player: ExoPlayer? = null
    // Configurable skip intervals (ms) used by the media session's rewind /
    // fast-forward buttons in Android Auto and the notification. Kept in sync
    // with the in-app setting via setSkipIntervals().
    private var seekForwardMs: Long = 30000
    private var seekBackMs: Long = 10000
    private var eventStreamHandler: AudioEventStreamHandler? = null
    private var sessionCallback: PinepodsLibrarySessionCallback? = null
    private var loudnessEnhancer: LoudnessEnhancer? = null
    private var volumeBoost = false
    private var mediaBrowserHelper: MediaBrowserHelper? = null
    private val binder = LocalBinder()
    private val handler = Handler(Looper.getMainLooper())
    private var positionUpdateRunnable: Runnable? = null
    // Ad-skip ranges (#790), in SECONDS. ExoPlayer's skipSilenceEnabled DSP can
    // only remove silence, not ads (which are content), so ads are skipped by
    // seeking past these ranges from the position poll. Cleared per-episode.
    private var adSkipSegments: List<Pair<Double, Double>> = emptyList()
    // The range last skipped and when, and ranges given up on because the
    // playhead landed back inside them (a stream that can't seek there).
    private var lastAdSkipIndex = -1
    private var lastAdSkipAt = 0L
    private val abandonedAdSkips = mutableSetOf<Int>()

    // Asked for by the app when it needs every second of the position with the
    // screen off (a sleep timer that stops at the end of a chapter).
    private var precisePosition = false
    private var streaming = false

    // Where the app shows the video, while it does. See updatePicture.
    private var videoSurface: Surface? = null
    private var showingPicture = false
    private var watching = false

    /** Told when someone starts or stops watching a playing video. */
    var onWatchingChanged: ((Boolean) -> Unit)? = null

    // Keeps the CPU up just after a pause, while the app sends the position to
    // the server: the player lets go of its own lock as soon as it pauses.
    private var savePositionLock: PowerManager.WakeLock? = null

    // Logs the player state a few seconds after an ad-skip seek if playback
    // hasn't resumed, to diagnose playback stalling at the end of a skipped ad.
    private val adSkipStallCheck = Runnable {
        val p = player ?: return@Runnable
        if (!p.isPlaying) {
            logPlayer("Ad-skip: not playing 5s after seek - ${describePlayer(p)}")
        }
    }

    // Between one episode ending and the next starting nothing is playing, so Media3 would
    // drop the foreground state, and Android 12+ then refuses to give it back with the
    // screen off. Held (with the CPU awake) while the app picks the next episode.
    private var awaitingNext = false

    // False when nothing plays by itself after this episode (queue auto-play off, nothing
    // queued), so there is nothing to stay awake for.
    var nextEpisodeExpected = true
    private var nextEpisodeWakeLock: PowerManager.WakeLock? = null
    private val awaitNextTimeout = Runnable {
        logPlayer("No next episode started; leaving the foreground")
        endAwaitNext()
        mediaSession?.let { onUpdateNotification(it, false) }
    }

    // After the pause Media3 keeps the service in the foreground for ten minutes, so the app
    // isn't frozen and may start playback again. An unloaded player would end that at once:
    // after an episode-count sleep the finished episode stays loaded for the window.
    private val shake by lazy {
        SleepShake(this, handler, canContinue = ::audible, position = ::getCurrentPosition,
            onShake = ::continueAfterShake, onExpired = { closeShakeWindow() })
    }
    private var stopAfterWindow = false

    inner class LocalBinder : Binder() {
        fun getService(): PinepodsMediaService = this@PinepodsMediaService
    }


    override fun onCreate() {
        super.onCreate()
        running = this
        Log.d(TAG, "PinepodsMediaService onCreate - thread: ${Thread.currentThread().name}")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "PinepodsMediaService onCreate - service starting")

        // Create notification channel for Android O+
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
            val channel = android.app.NotificationChannel(
                NOTIFICATION_CHANNEL_ID,
                "Pinepods Playback",
                android.app.NotificationManager.IMPORTANCE_LOW
            ).apply {
                description = "Pinepods podcast playback controls"
                setShowBadge(false)
            }
            val notificationManager = getSystemService(android.app.NotificationManager::class.java)
            notificationManager.createNotificationChannel(channel)
        }

        // Wrap init so a failure here can never leave the service without a
        // valid media session. Android Auto drops apps whose onGetSession
        // returns null, which is a likely cause of the app intermittently
        // disappearing from the car's app list.
        try {
            initializePlayer()
            initializeMediaLibrarySessionEarly()
        } catch (e: Exception) {
            Log.e(TAG, "Error during media service initialization", e)
            AudioPlayerPlugin.logToFlutter("ERROR", TAG, "Error during media service initialization: ${e.message}")
        }
    }

    /**
     * Best-effort (re)initialization used to guarantee a non-null session for
     * onGetSession. Safe to call repeatedly.
     */
    private fun ensureInitialized() {
        try {
            if (player == null) {
                initializePlayer()
            }
            if (mediaSession == null) {
                initializeMediaLibrarySessionEarly()
            }
        } catch (e: Exception) {
            Log.e(TAG, "ensureInitialized failed", e)
            AudioPlayerPlugin.logToFlutter("ERROR", TAG, "ensureInitialized failed: ${e.message}")
        }
    }

    /**
     * Initialize media library session early for Android Auto
     * This ensures the session is ready when Android Auto connects,
     * even before Flutter binds to the service
     */
    private fun initializeMediaLibrarySessionEarly() {
        if (mediaSession != null) {
            return
        }

        Log.d(TAG, "Early initialization of media library session for Android Auto")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "Early initialization of media library session for Android Auto")

        // Create session activity intent
        val sessionActivityIntent = packageManager?.getLaunchIntentForPackage(packageName)?.let {
            PendingIntent.getActivity(
                this,
                0,
                it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        }

        // Create minimal callback for early initialization
        sessionCallback = PinepodsLibrarySessionCallback(this, null, eventStreamHandler)

        // Build media library session using a ForwardingPlayer that hides the
        // "skip to next/previous track" commands so Android Auto / bluetooth /
        // the notification render REWIND and FAST-FORWARD buttons instead. With
        // a single-item podcast timeline the default next/prev buttons either do
        // nothing or seek to the very start of the episode ("back to start"),
        // which is what users were hitting. Rewind / fast-forward honor the
        // configurable increments below.
        val builder = MediaLibrarySession.Builder(this, createSeekOnlyPlayer(player!!), sessionCallback!!)
            .setId("pinepods_media_library_session")
            .setBitmapLoader(CacheBitmapLoader(DataSourceBitmapLoader(
                MoreExecutors.listeningDecorator(Executors.newSingleThreadExecutor()),
                DefaultDataSource.Factory(this, httpDataSourceFactory()),
            )))
            .also { sessionActivityIntent?.let { intent -> it.setSessionActivity(intent) } }

        mediaSession = builder.build()

        // Because we hide the skip-to-next/previous commands (see
        // createSeekOnlyPlayer), Media3's default transport UI would only leave
        // play/pause. Add explicit rewind / fast-forward buttons to the custom
        // layout so Android Auto and the notification show them and they trigger
        // the player's seekBack() / seekForward() (which honor the configurable
        // interval).
        applyCustomLayout()

        Log.d(TAG, "MediaLibrarySession built successfully - sessionId: ${mediaSession?.id}, token: ${mediaSession?.platformToken}")

        Log.d(TAG, "Media library session initialized early - ready for Android Auto")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "Media library session initialized early - ready for Android Auto")
    }

    /** Podcast hosts, and the user's server at whichever address is in use. */
    @androidx.annotation.OptIn(UnstableApi::class)
    private fun httpDataSourceFactory(): DataSource.Factory = ServerRoutingDataSource.Factory(
        DefaultHttpDataSource.Factory()
            .setAllowCrossProtocolRedirects(true)
            .setUserAgent(USER_AGENT)
            .setConnectTimeoutMs(15_000)
            .setReadTimeoutMs(20_000),
        USER_AGENT,
    )

    /** The player's sources, which know the server's address and keep what was streamed. */
    private var mediaSources: DefaultMediaSourceFactory? = null

    /** A second player for hearing a clip: no session, no notification. */
    @androidx.annotation.OptIn(UnstableApi::class)
    fun newPreviewPlayer(): ExoPlayer? = mediaSources?.let {
        ExoPlayer.Builder(this)
            .setMediaSourceFactory(it)
            .setAudioAttributes(audioAttributes(true), true)
            .setHandleAudioBecomingNoisy(true)
            .build()
    }

    @androidx.annotation.OptIn(UnstableApi::class)
    private fun initializePlayer() {
        // Keep about ten minutes of a stream buffered so playback rides out a dead zone.
        // Loading stops at the max and only resumes below the min, so the two sit close
        // together to stay near ten minutes ahead. Ten minutes of podcast audio is ~10 MB;
        // the byte cap only bites on unusually high bitrates, and BufferLimit on video.
        val loadControl = EpisodeLoadControl(
            allocator = DefaultAllocator(true, C.DEFAULT_BUFFER_SEGMENT_SIZE),
            minBufferMs = 540_000,   // 9 min
            maxBufferMs = 600_000,   // 10 min
            bufferForPlaybackMs = 2_500,  // Media3 default
            bufferForPlaybackAfterRebufferMs = 5_000,  // Media3 default
            targetBufferBytes = 48 * 1024 * 1024,
            backBufferMs = 60_000,  // Keep 60s back buffer for rewind without rebuffering
            limit = BufferLimit(maxBytes = 96 * 1024 * 1024, minAheadUs = 30_000_000),
        )


        // Podcast enclosures commonly sit behind tracking-redirect chains that
        // hop between http and https; ExoPlayer refuses those by default, which
        // makes some shows fail to start at all.
        val httpDataSourceFactory = httpDataSourceFactory()
        // Streams go through a disk cache, so rewinding past the in-memory
        // back buffer or replaying an episode doesn't download it again.
        // DefaultDataSource sends file:// (downloads) straight to disk and only
        // network URIs through the cache.
        val cachedHttpFactory = CacheDataSource.Factory()
            .setCache(streamCache(this))
            .setUpstreamDataSourceFactory(httpDataSourceFactory)
            .setFlags(CacheDataSource.FLAG_IGNORE_CACHE_ON_ERROR)
        val mediaSourceFactory = DefaultMediaSourceFactory(
            DefaultDataSource.Factory(this, cachedHttpFactory)
        ).setLoadErrorHandlingPolicy(ServerRetryPolicy())
        mediaSources = mediaSourceFactory

        // The playback loop only wakes when there is work to do (Media3's dynamic
        // scheduling, on by default). Two of its checks for a stuck player would
        // stop healthy playback: a call longer than ten minutes, and an episode
        // that runs past the length its file claims.
        player = ExoPlayer.Builder(this)
            .setMediaSourceFactory(mediaSourceFactory)
            .setLoadControl(loadControl)
            .setAudioAttributes(audioAttributes(pauseForInterruptions()), true)
            .setHandleAudioBecomingNoisy(true)  // Auto-pause when headphones disconnect
            .setWakeMode(C.WAKE_MODE_LOCAL)  // see updateWakeMode
            .setSeekBackIncrementMs(10000)  // 10 seconds rewind
            .setSeekForwardIncrementMs(30000)  // 30 seconds forward
            .setStuckSuppressedDetectionTimeoutMs(Int.MAX_VALUE)
            .setStuckPlayingNotEndingTimeoutMs(Int.MAX_VALUE)
            .build()

        updatePicture()

        // Listen to player events
        player?.addListener(object : Player.Listener {
            override fun onPlaybackStateChanged(playbackState: Int) {
                player?.let { logPlayer("Playback state changed - ${describePlayer(it)}") }
                sendPlaybackStateEvent()
                refreshWidget()

                // Handle completion. An empty player (play pressed with nothing
                // loaded) also ends at once; that finished nothing.
                if (playbackState == Player.STATE_ENDED && player?.currentMediaItem != null) {
                    if (nextEpisodeExpected) beginAwaitNext()
                    sendEvent(mapOf(
                        "type" to "completed"
                    ))
                }
            }

            override fun onIsPlayingChanged(isPlaying: Boolean) {
                logPlayer("Is playing changed: $isPlaying")
                updateWatching()
                sendPlaybackStateEvent()
                refreshWidget()

                // Start/stop position updates and foreground service
                if (isPlaying) {
                    startPositionUpdates()
                    enterForeground()
                    endAwaitNext()
                    savePositionLock?.let { if (it.isHeld) it.release() }
                } else {
                    stopPositionUpdates()
                    val stalled = player?.run { playWhenReady && playbackState == Player.STATE_BUFFERING } ?: false
                    if (!stalled) stayAwakeToSavePosition()
                }
            }

            override fun onPositionDiscontinuity(
                oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int
            ) {
                if (reason != Player.DISCONTINUITY_REASON_SEEK) return
                refreshPositionUpdates()
                shake.movedTo(newPosition.positionMs)
                // Media3 goes back to the start before playing a finished episode; see play()
                // in createSeekOnlyPlayer.
                if (!stopAfterWindow || newPosition.positionMs > 0) closeShakeWindow()
            }

            override fun onIsLoadingChanged(isLoading: Boolean) {
                updateWakeMode(isLoading)
            }

            override fun onAudioSessionIdChanged(audioSessionId: Int) {
                loudnessEnhancer?.release()
                loudnessEnhancer = null
                if (volumeBoost) applyVolumeBoost()
            }

            override fun onTracksChanged(tracks: Tracks) {
                updateWatching()
                // Empty while an episode loads: nothing is known about it yet.
                if (!tracks.isEmpty) sendVideoEvent(PictureSize.of(tracks))
            }

            override fun onVideoSizeChanged(videoSize: VideoSize) {
                val known = player?.currentTracks?.let { PictureSize.of(it) } ?: return
                if (known.width > 0 || videoSize.width <= 0) return
                // Some streams only tell once a frame has been decoded.
                sendVideoEvent(PictureSize.of(
                    "video/unknown", videoSize.width, videoSize.height, 0, videoSize.pixelWidthHeightRatio))
            }

            override fun onPlaybackParametersChanged(playbackParameters: PlaybackParameters) {
                refreshPositionUpdates()
            }

            override fun onSkipSilenceEnabledChanged(skipSilenceEnabled: Boolean) {
                refreshPositionUpdates()
            }

            // Pauses that don't come from our own controls (audio focus loss,
            // headphones unplugged, a media controller) are otherwise invisible.
            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                logPlayer("playWhenReady=$playWhenReady (reason ${playWhenReadyReason(reason)})")
                closeShakeWindow()
                refreshWidget()
            }

            override fun onPlaybackSuppressionReasonChanged(playbackSuppressionReason: Int) {
                logPlayer("Playback suppression reason: $playbackSuppressionReason")
                if (playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE) closeShakeWindow()
            }

            override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
                // A live stream that stalled or was paused for longer than the server keeps.
                if (error.errorCode == androidx.media3.common.PlaybackException.ERROR_CODE_BEHIND_LIVE_WINDOW) {
                    AudioPlayerPlugin.logToFlutter("INFO", TAG, "Fell behind the live stream, going on from now")
                    player?.run { seekToDefaultPosition(); prepare() }
                    return
                }
                Log.e(TAG, "Player error", error)
                AudioPlayerPlugin.logToFlutter("ERROR", TAG,
                    "Player error ${error.errorCodeName}: ${error.message}; cause: ${error.cause}")
                sendEvent(mapOf(
                    "type" to "error",
                    "code" to error.errorCode,
                    "message" to (error.message ?: "Unknown error"),
                    "position" to (player?.currentPosition?.toInt() ?: 0)
                ))
            }

            override fun onMediaMetadataChanged(mediaMetadata: MediaMetadata) {
                Log.d(TAG, "Media metadata changed: ${mediaMetadata.title}")
                refreshWidget()
            }
        })

        // Create media session
        val sessionActivityIntent = packageManager?.getLaunchIntentForPackage(packageName)?.let {
            PendingIntent.getActivity(
                this,
                0,
                it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        }

        Log.d(TAG, "Player initialized, media session will be created when plugin connects")
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? {
        Log.d(TAG, "onGetSession called - package: ${controllerInfo.packageName}, uid: ${controllerInfo.uid}, session exists: ${mediaSession != null}")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "onGetSession called by ${controllerInfo.packageName}, session=${if (mediaSession != null) "initialized" else "NULL"}")

        // Guarantee a session exists before returning; a null return makes
        // Android Auto drop the app from its list.
        if (mediaSession == null) {
            ensureInitialized()
        }

        if (mediaSession != null) {
            Log.d(TAG, "Returning MediaLibrarySession - id: ${mediaSession?.id}")
            AudioPlayerPlugin.logToFlutter("INFO", TAG, "Returning valid MediaLibrarySession to ${controllerInfo.packageName}")
        } else {
            Log.e(TAG, "ERROR: mediaSession is NULL when ${controllerInfo.packageName} requested it!")
            AudioPlayerPlugin.logToFlutter("ERROR", TAG, "mediaSession is NULL when ${controllerInfo.packageName} tried to connect!")
        }

        return mediaSession
    }

    /**
     * Initialize the media library session with browsing support
     * Called by AudioPlayerPlugin when it connects with the method channel
     * This replaces the early initialization with full Flutter connectivity
     */
    fun initializeMediaLibrarySession(methodChannel: io.flutter.plugin.common.MethodChannel) {
        Log.d(TAG, "Connecting Flutter method channel to media library session")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "Flutter connecting - updating MediaBrowserHelper")

        // Create MediaBrowserHelper with method channel
        mediaBrowserHelper = MediaBrowserHelper(this, methodChannel)

        // Update the callback with the real helper
        sessionCallback?.updateMediaBrowserHelper(mediaBrowserHelper!!)
        flushDartWaiters()

        // Now that Flutter can supply real data, invalidate any empty results
        // Android Auto cached while the helper was null (cold start). This makes
        // Auto re-query these nodes and replace the "no episodes" placeholders.
        notifyBrowseContentChanged()

        Log.d(TAG, "Media library session connected to Flutter - Android Auto browsing now fully functional")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "Flutter connected - MediaBrowserHelper ready, Android Auto should now have data")
    }

    private val dartWaiters = mutableListOf<CompletableDeferred<MediaBrowserHelper>>()

    private fun readyHelper(): MediaBrowserHelper? = if (dartReady) mediaBrowserHelper else null

    /**
     * The browse helper once the app is ready to act on requests (signed in,
     * services loaded), waiting while it starts up. Null if it isn't ready in
     * time, e.g. not signed in. Main thread only.
     */
    suspend fun awaitDart(timeoutMs: Long = 30_000): MediaBrowserHelper? {
        readyHelper()?.let { return it }
        val waiter = CompletableDeferred<MediaBrowserHelper>()
        dartWaiters.add(waiter)
        return withTimeoutOrNull(timeoutMs) { waiter.await() }
            .also { if (it == null) dartWaiters.remove(waiter) }
    }

    /** The app reports it can serve requests (see appReady in AudioPlayerPlugin). */
    fun onDartReady() {
        flushDartWaiters()
    }

    private fun flushDartWaiters() {
        val helper = readyHelper() ?: return
        val waiting = dartWaiters.toList()
        dartWaiters.clear()
        waiting.forEach { it.complete(helper) }
    }

    /**
     * Ask any connected browsers (Android Auto) to re-fetch the content nodes.
     * Called when Flutter connects and again once it can actually serve data,
     * so empty results cached in between are refreshed.
     */
    fun notifyBrowseContentChanged() {
        val session = mediaSession ?: return
        val contentIds = listOf(
            MediaBrowserHelper.ROOT_ID,
            MediaBrowserHelper.CURRENT_ID,
            MediaBrowserHelper.QUEUE_ID,
            MediaBrowserHelper.DOWNLOADS_ID,
            MediaBrowserHelper.MORE_ID,
            MediaBrowserHelper.SAVED_ID,
            MediaBrowserHelper.HISTORY_ID,
            MediaBrowserHelper.PODCASTS_ID,
            MediaBrowserHelper.PLAYLISTS_ID
        )
        for (id in contentIds) {
            try {
                session.notifyChildrenChanged(id, Int.MAX_VALUE, null)
            } catch (e: Exception) {
                Log.w(TAG, "notifyChildrenChanged failed for $id", e)
            }
        }
    }

    /**
     * Update the MediaBrowserHelper in the callback
     */
    fun updateMediaBrowserHelper(helper: MediaBrowserHelper) {
        sessionCallback?.updateMediaBrowserHelper(helper)
    }

    override fun onBind(intent: Intent?): IBinder? {
        val superBinder = super.onBind(intent)
        val action = intent?.action
        val packageName = intent?.`package`

        Log.d(TAG, "onBind called - action: $action, package: $packageName, superBinder: ${superBinder != null}")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "onBind: action=$action, package=$packageName, returningSuper=${superBinder != null}")

        // If this is a MediaBrowserService bind request, return the superclass binder
        // Otherwise return our LocalBinder
        return if (superBinder != null) {
            AudioPlayerPlugin.logToFlutter("INFO", TAG, "Returning MediaLibraryService binder for browsing")
            superBinder
        } else {
            AudioPlayerPlugin.logToFlutter("INFO", TAG, "Returning LocalBinder for Flutter")
            binder
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val action = intent?.action
        Log.d(TAG, "onStartCommand - action: $action, flags: $flags, startId: $startId")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "onStartCommand: action=$action")
        return super.onStartCommand(intent, flags, startId)
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        Log.d(TAG, "onTaskRemoved")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "onTaskRemoved - app task removed")
        // Media3 stops the service unless sound is coming out at this very moment, which
        // it isn't while a stream loads or the next episode is being picked.
        closeShakeWindow()
        if (awaitingNext || player?.playWhenReady == true) return
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        Log.d(TAG, "onDestroy called - cleaning up service")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "PinepodsMediaService onDestroy - service shutting down")

        if (running === this) running = null
        stopPositionUpdates()
        endAwaitNext()
        shake.release()
        savePositionLock?.let { if (it.isHeld) it.release() }
        PlayerWidget.update(this, PlayerWidget.State(null, null, null, isPlaying = false))
        mediaSession?.run {
            player.release()
            release()
            mediaSession = null
        }
        loudnessEnhancer?.release()
        loudnessEnhancer = null
        super.onDestroy()

        Log.d(TAG, "PinepodsMediaService destroyed")
        AudioPlayerPlugin.logToFlutter("INFO", TAG, "PinepodsMediaService destroyed successfully")
    }

    fun setEventStreamHandler(handler: AudioEventStreamHandler) {
        this.eventStreamHandler = handler
        // Update callback with event handler
        sessionCallback?.updateEventStreamHandler(handler)
        Log.d(TAG, "Event stream handler set")
    }

    private fun sendEvent(event: Map<String, Any>) {
        eventStreamHandler?.sendEvent(event)
    }

    override fun onUpdateNotification(session: MediaSession, startInForegroundRequired: Boolean) {
        super.onUpdateNotification(session, startInForegroundRequired || awaitingNext)
    }

    private fun beginAwaitNext() {
        awaitingNext = true
        handler.removeCallbacks(awaitNextTimeout)
        handler.postDelayed(awaitNextTimeout, AWAIT_NEXT_MS)
        val lock = nextEpisodeWakeLock ?: (getSystemService(POWER_SERVICE) as PowerManager)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "pinepods:next-episode")
            .apply { setReferenceCounted(false) }
            .also { nextEpisodeWakeLock = it }
        lock.acquire(AWAIT_NEXT_MS)
    }

    private fun endAwaitNext() {
        awaitingNext = false
        handler.removeCallbacks(awaitNextTimeout)
        nextEpisodeWakeLock?.let { if (it.isHeld) it.release() }
    }

    private fun stayAwakeToSavePosition() {
        val lock = savePositionLock ?: (getSystemService(POWER_SERVICE) as PowerManager)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "pinepods:save-position")
            .apply { setReferenceCounted(false) }
            .also { savePositionLock = it }
        lock.acquire(SAVE_POSITION_MS)
    }

    /**
     * Holds the Wi-Fi lock only while a stream is loading. It keeps the radio out of power
     * saving, and with ten minutes buffered a stream needs that for a few seconds a minute.
     */
    @androidx.annotation.OptIn(UnstableApi::class)
    private fun updateWakeMode(loading: Boolean) {
        player?.setWakeMode(if (streaming && loading) C.WAKE_MODE_NETWORK else C.WAKE_MODE_LOCAL)
    }

    /** Android can refuse this in the background; playback carries on without it. */
    private fun enterForeground() {
        try {
            startForeground(NOTIFICATION_ID, createNotification())
        } catch (e: IllegalStateException) {
            Log.w(TAG, "Not allowed to enter the foreground", e)
            AudioPlayerPlugin.logToFlutter("WARN", TAG, "Not allowed to enter the foreground: ${e.message}")
        }
    }

    /** Shows what's playing on the home-screen widget. */
    private fun refreshWidget() {
        val p = player ?: return
        val meta = p.currentMediaItem?.mediaMetadata
        val active = p.playbackState == Player.STATE_READY || p.playbackState == Player.STATE_BUFFERING
        PlayerWidget.update(this, PlayerWidget.State(
            title = meta?.title?.toString(),
            subtitle = meta?.artist?.toString(),
            artworkUri = meta?.artworkUri?.toString(),
            isPlaying = p.playWhenReady && active,
        ))
    }

    private fun sendPlaybackStateEvent() {
        player?.let { p ->
            val state = when {
                p.playbackState == Player.STATE_BUFFERING -> "buffering"
                p.isPlaying -> "playing"
                p.playbackState == Player.STATE_ENDED -> "completed"
                p.playbackState == Player.STATE_IDLE -> "stopped"
                else -> "paused"
            }

            // For a live stream ExoPlayer reports a place in the window it can
            // still load, which moves on by itself and means nothing later.
            val live = p.isCurrentMediaItemLive
            val duration = if (live || p.duration == C.TIME_UNSET) 0L else p.duration

            sendEvent(mapOf(
                "type" to "playbackState",
                "state" to state,
                "position" to if (live) 0L else p.currentPosition,
                "bufferedPosition" to if (live) 0L else p.bufferedPosition,
                "duration" to duration,
                "live" to live,
                "speed" to p.playbackParameters.speed
            ))
        }
    }

    private fun startPositionUpdates() {
        stopPositionUpdates()
        positionUpdateRunnable = object : Runnable {
            override fun run() {
                applyAdSkipIfNeeded()
                sendPlaybackStateEvent()
                // The skip can have started a new round of looks.
                if (positionUpdateRunnable !== this) return
                handler.postDelayed(this, PositionTicks.delayMs(
                    visible = appVisible,
                    precise = precisePosition,
                    trimmingSilence = player?.skipSilenceEnabled ?: false,
                    msToNextAd = msToNextAd(),
                ))
            }
        }
        handler.post(positionUpdateRunnable!!)
    }

    /** Look now, and work out afresh when to look next. */
    private fun refreshPositionUpdates() {
        if (positionUpdateRunnable != null) startPositionUpdates()
    }

    fun setPrecisePosition(enabled: Boolean) {
        if (precisePosition == enabled) return
        precisePosition = enabled
        refreshPositionUpdates()
    }

    private fun stopPositionUpdates() {
        positionUpdateRunnable?.let {
            handler.removeCallbacks(it)
            positionUpdateRunnable = null
        }
    }

    // Public API for Flutter

    fun playEpisode(url: String, startPosition: Int, isLocal: Boolean, metadata: Map<String, Any>?) {
        Log.d(TAG, "playEpisode: url=$url, startPosition=$startPosition, isLocal=$isLocal")
        stopAfterWindow = false
        closeShakeWindow()
        shake.movedTo(startPosition.toLong())

        player?.let { p ->
            try {
                // For local downloads `url` is a raw filesystem path (which may
                // contain spaces and has no scheme). Uri.parse() leaves it
                // scheme-less and unencoded, so ExoPlayer fails to load it and
                // never reports a duration (player shows 00:00 and won't scrub).
                // Uri.fromFile() builds a properly-encoded file:// URI.
                val uri = if (isLocal) Uri.fromFile(File(url)) else Uri.parse(url)

                streaming = !isLocal
                updateWakeMode(loading = true)

                // Build media metadata
                val mediaMetadataBuilder = MediaMetadata.Builder()
                if (metadata != null) {
                    (metadata["title"] as? String)?.let { mediaMetadataBuilder.setTitle(it) }
                    (metadata["artist"] as? String)?.let { mediaMetadataBuilder.setArtist(it) }
                    (metadata["artwork"] as? String)?.let { artwork ->
                        try {
                            val artworkUri = Uri.parse(artwork)
                            mediaMetadataBuilder.setArtworkUri(artworkUri)
                        } catch (e: Exception) {
                            Log.w(TAG, "Failed to parse artwork URI: $artwork", e)
                        }
                    }
                }

                val builtMetadata = mediaMetadataBuilder.build()
                val mediaItem = MediaItem.Builder()
                    .setUri(uri)
                    .setMediaMetadata(builtMetadata)
                    .build()

                Log.d(TAG, "Playing: ${builtMetadata.title} by ${builtMetadata.artist}")
                Log.d(TAG, "Media item URI: $uri, startPosition: $startPosition")

                // New episode: drop the previous episode's ad-skip ranges. The
                // Dart layer re-supplies them via setAdSkipSegments after load.
                resetAdSkips(emptyList())

                // Start at the resume point directly: preparing first and seeking
                // after would begin loading from 0 and then request again.
                p.setMediaItem(mediaItem, startPosition.coerceAtLeast(0).toLong())
                p.prepare()
                p.play()

                Log.d(TAG, "Episode playback started, player state: ${p.playbackState}, isPlaying: ${p.isPlaying}")
            } catch (e: Exception) {
                Log.e(TAG, "Error playing episode", e)
                sendEvent(mapOf(
                    "type" to "error",
                    "code" to -1,
                    "message" to (e.message ?: "Failed to play episode")
                ))
            }
        }
    }

    fun play() {
        Log.d(TAG, "play")
        closeShakeWindow()
        player?.let { p ->
            // After an error (or a stop) the player is idle and play() alone is a
            // no-op; re-prepare so the current item loads again from where it was.
            if (p.playbackState == Player.STATE_IDLE && p.mediaItemCount > 0) {
                p.prepare()
            }
            p.play()
        }
    }

    fun pause() {
        Log.d(TAG, "pause")
        closeShakeWindow()
        player?.pause()
    }

    /** The sleep timer's own pause: a shake continues for a while after it. */
    internal fun pauseForSleep(options: ShakeOptions) {
        val wasPlaying = audible()
        pause()
        if (!wasPlaying) return shake.stop()
        shake.setOptions(options)
        shake.openWindow()
    }

    /**
     * The last episode of a sleep timer finished: [stop], but a shake goes on to the next. Only
     * for when the app knows of a next one that would have played without the timer.
     */
    internal fun stopForSleep(options: ShakeOptions) {
        if (player?.playbackState != Player.STATE_ENDED) return stop()
        endAwaitNext()
        player?.pause()
        shake.setOptions(options)
        shake.openWindow()
        if (shake.windowOpen) stopAfterWindow = true else stop()
    }

    /** Sound is coming out, or about to. Not at the end of an episode: what follows is up to the app. */
    private fun audible(): Boolean = player?.run {
        playWhenReady && playbackSuppressionReason == Player.PLAYBACK_SUPPRESSION_REASON_NONE &&
            (playbackState == Player.STATE_READY || playbackState == Player.STATE_BUFFERING)
    } ?: false

    internal fun watchShake(options: ShakeOptions, fadeInMs: Long, endsInMs: Long) {
        shake.setOptions(options)
        shake.watchFade(fadeInMs, endsInMs)
    }

    fun stopShake() {
        closeShakeWindow()
        shake.stop()
    }

    /** The sleep timer menu is open and has shakes on ([options]), or not any more (null). */
    internal fun tryShake(options: ShakeOptions?) {
        options?.let { shake.setOptions(it) }
        shake.setVisible(appVisible)
        shake.setTrying(options != null)
    }

    fun hasShakeSensor() = shake.available

    private fun continueAfterShake(fadeStartMs: Long?) {
        logPlayer("Shaken: continuing after the sleep timer")
        stopAfterWindow = false
        // Awake and in the foreground until the app has playback going again.
        if (!audible()) beginAwaitNext()
        sendEvent(buildMap {
            put("type", "shake")
            fadeStartMs?.let { put("fadeStart", it) }
        })
    }

    private fun closeShakeWindow() {
        if (shake.windowOpen) shake.stop()
        if (stopAfterWindow) stop()
    }

    fun stop() {
        Log.d(TAG, "stop")
        stopAfterWindow = false
        shake.stop()
        endAwaitNext()
        player?.stop()
        player?.clearMediaItems()
        resetAdSkips(emptyList())
    }

    fun seek(positionMs: Int) {
        Log.d(TAG, "seek to $positionMs ms")
        if (player?.isCurrentMediaItemLive == true) return
        player?.seekTo(positionMs.toLong())
    }

    fun fastForward(milliseconds: Int) {
        player?.let { p ->
            if (p.isCurrentMediaItemLive) return
            // The length isn't known until the episode has loaded.
            val end = if (p.duration == C.TIME_UNSET) Long.MAX_VALUE else p.duration
            val newPosition = (p.currentPosition + milliseconds).coerceAtMost(end)
            p.seekTo(newPosition)
            Log.d(TAG, "fastForward by $milliseconds ms to $newPosition")
        }
    }

    fun rewind(milliseconds: Int) {
        player?.let { p ->
            if (p.isCurrentMediaItemLive) return
            val newPosition = (p.currentPosition - milliseconds).coerceAtLeast(0)
            p.seekTo(newPosition)
            Log.d(TAG, "rewind by $milliseconds ms to $newPosition")
        }
    }

    /**
     * Update the skip intervals used by the media session's rewind /
     * fast-forward buttons (Android Auto, bluetooth, notification) so they
     * match the user's in-app setting.
     */
    fun setSkipIntervals(forwardMs: Long, backwardMs: Long) {
        seekForwardMs = if (forwardMs > 0) forwardMs else seekForwardMs
        seekBackMs = if (backwardMs > 0) backwardMs else seekBackMs
        Log.d(TAG, "setSkipIntervals: forward=${seekForwardMs}ms back=${seekBackMs}ms")
    }

    /**
     * Publishes rewind / fast-forward buttons to the media session's custom
     * layout so Android Auto and the media notification render them. They use
     * the built-in seek player commands, which the ForwardingPlayer maps to the
     * configurable increments.
     */
    private fun applyCustomLayout() {
        val session = mediaSession ?: return
        val rewindButton = CommandButton.Builder()
            .setSessionCommand(SessionCommand(PinepodsLibrarySessionCallback.ACTION_REWIND, android.os.Bundle.EMPTY))
            .setIconResId(R.drawable.ic_car_rewind)
            .setDisplayName("Rewind")
            .build()
        val fastForwardButton = CommandButton.Builder()
            .setSessionCommand(SessionCommand(PinepodsLibrarySessionCallback.ACTION_FAST_FORWARD, android.os.Bundle.EMPTY))
            .setIconResId(R.drawable.ic_car_fast_forward)
            .setDisplayName("Fast forward")
            .build()
        session.setCustomLayout(listOf(rewindButton, fastForwardButton))
    }

    /**
     * Wraps the ExoPlayer for use by the MediaLibrarySession so that only
     * time-based seeking (rewind / fast-forward) is exposed to Android Auto and
     * media controllers — not episode-level skip-to-next/previous. Increments
     * are read live from [seekForwardMs] / [seekBackMs] so the configurable
     * setting is honored without rebuilding the session.
     */
    private fun createSeekOnlyPlayer(base: Player): Player {
        return object : ForwardingPlayer(base) {
            // Only controllers (system UI, Android Auto, bluetooth) stop through
            // here; the app's own stop goes to the ExoPlayer directly. Some
            // bluetooth/car devices send a STOP key in reaction to the brief
            // buffer of an ad-skip seek, so ignore those, and otherwise pause
            // rather than unload the episode.
            override fun stop() {
                val sinceAdSkip = SystemClock.elapsedRealtime() - lastAdSkipAt
                if (sinceAdSkip < 3000) {
                    logPlayer("Ignoring controller stop ${sinceAdSkip}ms after ad skip - ${describePlayer(base)}")
                    return
                }
                logPlayer("Stop requested by a media controller; pausing - ${describePlayer(base)}")
                pause()
            }

            override fun pause() {
                closeShakeWindow()
                super.pause()
            }

            override fun play() {
                if (!stopAfterWindow) return super.play()
                // The sleep timer is done with this episode: go on as after any other stop.
                closeShakeWindow()
                serviceScope.launch { awaitDart()?.resumePlayback() }
            }

            override fun getAvailableCommands(): Player.Commands {
                return super.getAvailableCommands().buildUpon()
                    .remove(Player.COMMAND_SEEK_TO_NEXT)
                    .remove(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
                    .remove(Player.COMMAND_SEEK_TO_PREVIOUS)
                    .remove(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM)
                    .add(Player.COMMAND_SEEK_BACK)
                    .add(Player.COMMAND_SEEK_FORWARD)
                    .build()
            }

            override fun getSeekForwardIncrement(): Long = seekForwardMs

            override fun getSeekBackIncrement(): Long = seekBackMs

            override fun seekForward() {
                if (isCurrentMediaItemLive) return
                val max = if (duration == C.TIME_UNSET) Long.MAX_VALUE else duration
                seekTo((currentPosition + seekForwardMs).coerceAtMost(max))
            }

            override fun seekBack() {
                if (isCurrentMediaItemLive) return
                seekTo((currentPosition - seekBackMs).coerceAtLeast(0))
            }
        }
    }

    fun setPlaybackSpeed(speed: Float) {
        Log.d(TAG, "setPlaybackSpeed: $speed")
        player?.setPlaybackSpeed(speed)
    }

    fun setTrimSilence(enabled: Boolean) {
        Log.d(TAG, "setTrimSilence: $enabled")
        player?.skipSilenceEnabled = enabled
    }

    // Ad-skip (#790): replace the active ad ranges (seconds). Empty list clears.
    // The position poll seeks past any range the playhead enters.
    fun setAdSkipSegments(segments: List<Pair<Double, Double>>) {
        Log.d(TAG, "setAdSkipSegments: ${segments.size} range(s)")
        resetAdSkips(segments.sortedBy { it.first })
        refreshPositionUpdates()
    }

    private fun resetAdSkips(segments: List<Pair<Double, Double>>) {
        handler.removeCallbacks(adSkipStallCheck)
        adSkipSegments = segments
        lastAdSkipIndex = -1
        abandonedAdSkips.clear()
    }

    /** Real time until the playhead reaches the next ad to skip. */
    private fun msToNextAd(): Long? {
        val p = player ?: return null
        if (adSkipSegments.isEmpty()) return null
        val posMs = p.currentPosition
        val speed = p.playbackParameters.speed.takeIf { it > 0f } ?: 1f
        val nextStartMs = adSkipSegments
            .filterIndexed { index, _ -> index !in abandonedAdSkips }
            .map { (it.first * 1000).toLong() }
            .firstOrNull { it > posMs } ?: return null
        return ((nextStartMs - posMs) / speed).toLong()
    }

    // Called from the position poll. If the playhead is inside an
    // active ad range, seek to its end. Times are seconds; ExoPlayer is ms.
    // Uses a 0.25s tail tolerance (matching iOS) to avoid boundary seek-loops.
    //
    // Waits until the item is ready with a known length: an episode that opens
    // on an ad would otherwise seek while still preparing, fighting the
    // start-position seek.
    private fun applyAdSkipIfNeeded() {
        if (adSkipSegments.isEmpty()) return
        val p = player ?: return
        if (p.playbackState != Player.STATE_READY || p.isCurrentMediaItemLive) return
        val durationMs = p.duration
        if (durationMs == C.TIME_UNSET || durationMs <= 0) return
        val posMs = p.currentPosition
        if (posMs < 0) return
        for ((index, range) in adSkipSegments.withIndex()) {
            if (index in abandonedAdSkips) continue
            val startMs = (range.first * 1000).toLong()
            val endMs = minOf((range.second * 1000).toLong(), durationMs)
            if (posMs >= startMs && posMs < endMs - 250) {
                // Back inside the range just skipped: the seek didn't take (or
                // the user went back to hear it). Leave it alone rather than loop.
                val now = SystemClock.elapsedRealtime()
                if (index == lastAdSkipIndex && now - lastAdSkipAt < 5000) {
                    logPlayer("Ad-skip: back inside range $index after skipping it; leaving it")
                    abandonedAdSkips.add(index)
                    return
                }
                lastAdSkipIndex = index
                lastAdSkipAt = now
                logPlayer("Ad-skip: range $index, seeking from ${posMs}ms to ${endMs}ms - ${describePlayer(p)}")
                p.seekTo(endMs)
                handler.removeCallbacks(adSkipStallCheck)
                handler.postDelayed(adSkipStallCheck, 5000)
                break
            }
        }
    }

    // Native player events go to the app log too, so exported logs show them.
    private fun logPlayer(message: String) {
        Log.d(TAG, message)
        AudioPlayerPlugin.logToFlutter("INFO", TAG, message)
    }

    private fun describePlayer(p: Player): String {
        val state = when (p.playbackState) {
            Player.STATE_IDLE -> "IDLE"
            Player.STATE_BUFFERING -> "BUFFERING"
            Player.STATE_READY -> "READY"
            Player.STATE_ENDED -> "ENDED"
            else -> p.playbackState.toString()
        }
        return "state=$state playWhenReady=${p.playWhenReady} isPlaying=${p.isPlaying} " +
            "suppression=${p.playbackSuppressionReason} isLoading=${p.isLoading} " +
            "pos=${p.currentPosition}ms buffered=${p.bufferedPosition}ms duration=${p.duration}ms"
    }

    private fun playWhenReadyReason(reason: Int): String = when (reason) {
        Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST -> "user request"
        Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS -> "audio focus loss"
        Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY -> "audio becoming noisy"
        Player.PLAY_WHEN_READY_CHANGE_REASON_REMOTE -> "remote"
        Player.PLAY_WHEN_READY_CHANGE_REASON_END_OF_MEDIA_ITEM -> "end of media item"
        else -> reason.toString()
    }

    /** Where to show the video, or null when the app isn't showing it. */
    fun setVideoSurface(surface: Surface?) {
        if (videoSurface === surface) return
        videoSurface = surface
        updatePicture()
    }

    /**
     * Video is only decoded while someone can see it. Turning its track off and on leaves
     * the audio playing.
     */
    @androidx.annotation.OptIn(UnstableApi::class)
    private fun updatePicture() {
        val p = player ?: return
        val surface = if (appVisible) videoSurface else null
        val show = surface != null
        if (show) p.setVideoSurface(surface)
        p.trackSelectionParameters = p.trackSelectionParameters.buildUpon()
            .setTrackTypeDisabled(C.TRACK_TYPE_VIDEO, !show)
            .build()
        if (!show && showingPicture) p.setVideoSurface(null)
        if (show != showingPicture) logPlayer(if (show) "Showing the video" else "Video off, audio only")
        showingPicture = show
        updateWatching()
    }

    private fun updateWatching() {
        val p = player ?: return
        val now = showingPicture && p.isPlaying && p.currentTracks.isTypeSelected(C.TRACK_TYPE_VIDEO)
        if (now == watching) return
        watching = now
        onWatchingChanged?.invoke(now)
    }

    private fun sendVideoEvent(size: PictureSize?) {
        sendEvent(mapOf(
            "type" to "video",
            "hasVideo" to (size != null),
            "width" to (size?.width ?: 0),
            "height" to (size?.height ?: 0),
            "rotation" to (size?.rotation ?: 0),
        ))
    }

    // Player output volume (0-1), used to fade out at the end of a sleep timer.
    fun setVolume(volume: Float) {
        player?.volume = volume.coerceIn(0f, 1f)
    }

    // Media3 pauses for a "may duck" focus loss (a notification sound) when the
    // content is speech and only lowers the volume otherwise, so the content type
    // is what decides whether another app's short sounds pause playback.
    private fun audioAttributes(pauseForInterruptions: Boolean): AudioAttributes =
        AudioAttributes.Builder()
            .setContentType(
                if (pauseForInterruptions) C.AUDIO_CONTENT_TYPE_SPEECH else C.AUDIO_CONTENT_TYPE_MUSIC
            )
            .setUsage(C.USAGE_MEDIA)
            .build()

    // Kept natively too, so a cold start from Android Auto without Dart applies it.
    private fun pauseForInterruptions(): Boolean =
        getSharedPreferences(PLAYBACK_PREFS, MODE_PRIVATE).getBoolean(KEY_PAUSE_FOR_INTERRUPTIONS, true)

    fun setPauseForInterruptions(enabled: Boolean) {
        if (enabled == pauseForInterruptions()) return
        Log.d(TAG, "setPauseForInterruptions: $enabled")
        getSharedPreferences(PLAYBACK_PREFS, MODE_PRIVATE).edit()
            .putBoolean(KEY_PAUSE_FOR_INTERRUPTIONS, enabled).apply()
        player?.setAudioAttributes(audioAttributes(enabled), true)
    }

    fun setVolumeBoost(enabled: Boolean) {
        Log.d(TAG, "setVolumeBoost: $enabled")
        volumeBoost = enabled
        applyVolumeBoost()
    }

    private fun applyVolumeBoost() {
        try {
            // Made on first use: even switched off, an effect has the system run all the
            // audio through its effects path. The player gets its audio session a moment
            // after it is created; see onAudioSessionIdChanged.
            val session = player?.audioSessionId ?: C.AUDIO_SESSION_ID_UNSET
            if (volumeBoost && loudnessEnhancer == null && session != C.AUDIO_SESSION_ID_UNSET) {
                loudnessEnhancer = LoudnessEnhancer(session)
            }
            loudnessEnhancer?.let { enhancer ->
                if (volumeBoost) {
                    enhancer.setTargetGain(800)  // 0.8 gain (same as old implementation)
                    enhancer.enabled = true
                } else {
                    enhancer.enabled = false
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "Failed to set volume boost", e)
        }
    }

    fun getCurrentPosition(): Long {
        val p = player ?: return 0
        return if (p.isCurrentMediaItemLive) 0 else p.currentPosition
    }

    fun getDuration(): Long {
        val p = player ?: return 0
        return if (p.isCurrentMediaItemLive || p.duration == C.TIME_UNSET) 0L else p.duration
    }

    private fun createNotification(): Notification {
        val sessionActivity = packageManager?.getLaunchIntentForPackage(packageName)?.let {
            PendingIntent.getActivity(
                this,
                0,
                it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        }

        val currentMetadata = player?.currentMediaItem?.mediaMetadata
        val title = currentMetadata?.title?.toString() ?: "Pinepods"
        val artist = currentMetadata?.artist?.toString() ?: "Loading..."

        val builder = NotificationCompat.Builder(this, NOTIFICATION_CHANNEL_ID)
            .setContentTitle(title)
            .setContentText(artist)
            .setSmallIcon(android.R.drawable.ic_media_play)
            .setContentIntent(sessionActivity)
            .setOngoing(true)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)

        // Use MediaStyle if we have a media session
        mediaSession?.let { session ->
            builder.setStyle(
                androidx.media.app.NotificationCompat.MediaStyle()
                    .setMediaSession(MediaSessionCompat.Token.fromToken(session.platformToken))
            )
        }

        return builder.build()
    }

    companion object {
        private const val TAG = "PinepodsMediaService"
        private const val NOTIFICATION_CHANNEL_ID = "pinepods_playback"
        private const val NOTIFICATION_ID = 1
        private const val USER_AGENT = "PinePods/1.0 (Android; Podcast Client)"
        private const val AWAIT_NEXT_MS = 60_000L
        private const val SAVE_POSITION_MS = 10_000L
        private const val STREAM_CACHE_BYTES = 256L * 1024 * 1024

        // Set once the app has signed in and loaded its services. Per process,
        // like the engine, so it outlives a recreated service.
        internal var dartReady = false

        private var running: PinepodsMediaService? = null

        /** Whether the app is on screen, so its position display needs feeding. Main thread. */
        var appVisible = false
            set(value) {
                if (field == value) return
                field = value
                running?.refreshPositionUpdates()
                running?.updatePicture()
                running?.shake?.setVisible(value)
            }

        private const val PLAYBACK_PREFS = "pinepods_playback"
        private const val KEY_PAUSE_FOR_INTERRUPTIONS = "pause_for_interruptions"

        // One SimpleCache per directory per process, so it outlives the service.
        private var streamCache: SimpleCache? = null

        @androidx.annotation.OptIn(UnstableApi::class)
        @Synchronized
        private fun streamCache(context: android.content.Context): SimpleCache =
            streamCache ?: SimpleCache(
                File(context.cacheDir, "stream_cache"),
                LeastRecentlyUsedCacheEvictor(STREAM_CACHE_BYTES),
                StandaloneDatabaseProvider(context),
            ).also { streamCache = it }
    }
}
