package com.gooseberrydevelopment.pinepods.audio

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Tracks
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.upstream.DefaultAllocator
import kotlin.math.roundToInt

/**
 * The size a video is shown at, or 0 x 0 until it is known, and how far its frames have to
 * be turned clockwise when the surface doesn't do so itself.
 */
internal data class PictureSize(val width: Int, val height: Int, val rotation: Int) {
    companion object {
        /** Null for a track that is a still image rather than a video. */
        fun of(mimeType: String?, width: Int, height: Int, rotation: Int, pixelRatio: Float): PictureSize? {
            if (mimeType == null || !mimeType.startsWith("video/") || mimeType == "video/mjpeg") return null
            val turned = ((rotation % 360) + 360) % 360
            if (width <= 0 || height <= 0) return PictureSize(0, 0, turned)
            val shownWidth = (width * (if (pixelRatio > 0f) pixelRatio else 1f)).roundToInt()
            return if (turned % 180 == 90) PictureSize(height, shownWidth, turned) else PictureSize(shownWidth, height, turned)
        }

        /** The video in what is playing that this device can show, whether or not it is being decoded. */
        @OptIn(UnstableApi::class)
        fun of(tracks: Tracks): PictureSize? {
            for (group in tracks.groups) {
                if (group.type != C.TRACK_TYPE_VIDEO) continue
                for (i in 0 until group.length) {
                    if (!group.isTrackSupported(i, true)) continue
                    val f = group.getTrackFormat(i)
                    of(f.sampleMimeType, f.width, f.height, f.rotationDegrees, f.pixelWidthHeightRatio)?.let { return it }
                }
            }
            return null
        }
    }
}

/**
 * Keeps ten minutes of video from filling the memory. Audio never comes near the limit.
 * Loading stops at [maxBytes] and carries on at three quarters of it, except that there is
 * always [minAheadUs] ready to play.
 */
internal class BufferLimit(private val maxBytes: Int, private val minAheadUs: Long) {
    private var full = false

    fun allowsLoading(allocatedBytes: Int, bufferedUs: Long): Boolean {
        full = if (full) allocatedBytes > maxBytes / 4 * 3 else allocatedBytes >= maxBytes
        return !full || bufferedUs < minAheadUs
    }
}

@OptIn(UnstableApi::class)
internal class EpisodeLoadControl(
    private val allocator: DefaultAllocator,
    minBufferMs: Int,
    maxBufferMs: Int,
    bufferForPlaybackMs: Int,
    bufferForPlaybackAfterRebufferMs: Int,
    targetBufferBytes: Int,
    backBufferMs: Int,
    private val limit: BufferLimit,
) : DefaultLoadControl(
    allocator,
    /* minBufferMs, and the same for files on the device = */ minBufferMs, minBufferMs,
    /* maxBufferMs = */ maxBufferMs, maxBufferMs,
    /* bufferForPlaybackMs = */ bufferForPlaybackMs, bufferForPlaybackMs,
    /* bufferForPlaybackAfterRebufferMs = */ bufferForPlaybackAfterRebufferMs, bufferForPlaybackAfterRebufferMs,
    targetBufferBytes,
    /* prioritizeTimeOverSizeThresholds = */ true, true,
    backBufferMs,
    /* retainBackBufferFromKeyframe = */ true,
) {
    override fun shouldContinueLoading(parameters: LoadControl.Parameters): Boolean {
        val allowed = limit.allowsLoading(allocator.totalBytesAllocated, parameters.bufferedDurationUs)
        return super.shouldContinueLoading(parameters) && allowed
    }
}
