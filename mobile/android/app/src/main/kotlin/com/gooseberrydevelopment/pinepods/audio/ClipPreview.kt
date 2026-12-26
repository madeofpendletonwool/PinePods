package com.gooseberrydevelopment.pinepods.audio

import android.net.Uri
import android.os.Handler
import android.os.Looper
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import io.flutter.plugin.common.BinaryMessenger
import io.flutter.plugin.common.MethodChannel
import java.io.File

/**
 * Plays one stretch of an episode by itself: the player, its position and the media notification
 * know nothing of it.
 */
class ClipPreview(messenger: BinaryMessenger, private val newPlayer: () -> ExoPlayer?) {
    private val channel = MethodChannel(messenger, "com.pinepods/clip_preview")
    private val handler = Handler(Looper.getMainLooper())
    private var player: ExoPlayer? = null
    private var startMs = 0L

    private val tick = object : Runnable {
        override fun run() {
            val playing = player ?: return
            if (playing.isPlaying) channel.invokeMethod("position", (startMs + playing.currentPosition) / 1000.0)
            handler.postDelayed(this, 100)
        }
    }

    init {
        channel.setMethodCallHandler { call, result ->
            when (call.method) {
                "play" -> {
                    val url = call.argument<String>("url")
                    val start = call.argument<Double>("start")
                    val end = call.argument<Double>("end")
                    if (url == null || start == null || end == null) {
                        result.error("INVALID_ARGUMENT", "url, start and end are needed", null)
                    } else {
                        val isLocal = call.argument<Boolean>("isLocal") ?: false
                        play(if (isLocal) Uri.fromFile(File(url)) else Uri.parse(url), start, end)
                        result.success(null)
                    }
                }
                "stop" -> {
                    stop()
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    private fun play(uri: Uri, start: Double, end: Double) {
        stop()
        val next = newPlayer()
        if (next == null) {
            channel.invokeMethod("failed", null)
            return
        }
        startMs = (start * 1000).toLong()
        player = next
        next.addListener(object : Player.Listener {
            override fun onPlaybackStateChanged(state: Int) {
                if (state == Player.STATE_ENDED) finish("ended")
            }

            override fun onPlayerError(error: PlaybackException) = finish("failed")

            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                // Headphones pulled out, or another app starting to play.
                if (!playWhenReady) finish("interrupted")
            }

            private fun finish(event: String) {
                if (player !== next) return
                // The player can't be released from within its own callback.
                handler.post {
                    if (player === next) {
                        stop()
                        channel.invokeMethod(event, null)
                    }
                }
            }
        })
        next.setMediaItem(
            MediaItem.Builder().setUri(uri).setClippingConfiguration(
                MediaItem.ClippingConfiguration.Builder()
                    .setStartPositionMs(startMs)
                    .setEndPositionMs((end * 1000).toLong())
                    .build()
            ).build()
        )
        next.prepare()
        next.play()
        handler.post(tick)
    }

    private fun stop() {
        handler.removeCallbacks(tick)
        val old = player
        player = null
        old?.release()
    }

    fun dispose() {
        stop()
        channel.setMethodCallHandler(null)
    }
}
