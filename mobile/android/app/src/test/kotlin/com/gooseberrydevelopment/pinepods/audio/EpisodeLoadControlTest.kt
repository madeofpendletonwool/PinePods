package com.gooseberrydevelopment.pinepods.audio

import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Timeline
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.SinglePeriodTimeline
import androidx.media3.exoplayer.upstream.DefaultAllocator
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Asks the way the player does, so a Media3 update that calls something else shows up here. */
class EpisodeLoadControlTest {
    private val segment = 1024
    private val player = PlayerId("test")
    private val timeline: Timeline = SinglePeriodTimeline(
        3_600_000_000, /* isSeekable = */ true, /* isDynamic = */ false, /* useLiveConfiguration = */ false,
        /* manifest = */ null, MediaItem.EMPTY)
    private val control: LoadControl = EpisodeLoadControl(
        allocator = DefaultAllocator(true, segment),
        minBufferMs = 540_000,
        maxBufferMs = 600_000,
        bufferForPlaybackMs = 2_500,
        bufferForPlaybackAfterRebufferMs = 5_000,
        targetBufferBytes = 48 * segment,
        backBufferMs = 60_000,
        limit = BufferLimit(maxBytes = 100 * segment, minAheadUs = 30_000_000),
    ).also { it.onPrepared(player) }
    private val memory = control.getAllocator(player)

    private fun keepsLoading(bufferedMs: Long) = control.shouldContinueLoading(LoadControl.Parameters(
        player, timeline, MediaSource.MediaPeriodId(timeline.getUidOfPeriod(0)),
        /* playbackPositionUs = */ 0, bufferedMs * 1000, /* playbackSpeed = */ 1f, /* playWhenReady = */ true,
        /* rebuffering = */ false, /* targetLiveOffsetUs = */ C.TIME_UNSET, /* lastRebufferRealtimeMs = */ C.TIME_UNSET))

    @Test
    fun aBigVideoStopsLoadingAtTheLimit() {
        val held = List(99) { memory.allocate() }
        assertTrue(keepsLoading(bufferedMs = 60_000))

        val last = memory.allocate()
        assertEquals(100 * segment, memory.totalBytesAllocated)
        assertFalse(keepsLoading(bufferedMs = 60_000))
        assertTrue("always something to play", keepsLoading(bufferedMs = 20_000))

        memory.release(last)
        assertFalse("not before there is room again", keepsLoading(bufferedMs = 60_000))
        held.take(24).forEach { memory.release(it) }
        assertTrue(keepsLoading(bufferedMs = 60_000))
    }

    @Test
    fun audioLoadsTenMinutes() {
        repeat(20) { memory.allocate() }
        assertTrue(keepsLoading(bufferedMs = 530_000))
        assertTrue(keepsLoading(bufferedMs = 590_000))
        assertFalse(keepsLoading(bufferedMs = 600_000))
        assertFalse(keepsLoading(bufferedMs = 560_000))
        assertTrue(keepsLoading(bufferedMs = 530_000))
    }
}
