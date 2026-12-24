package com.gooseberrydevelopment.pinepods.audio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VideoPictureTest {
    private fun size(mime: String? = "video/avc", w: Int = 1280, h: Int = 720, rotation: Int = 0, ratio: Float = 1f) =
        PictureSize.of(mime, w, h, rotation, ratio)

    @Test
    fun showsAVideoTheWayItWasFilmed() {
        assertEquals(PictureSize(1280, 720, 0), size())
        assertEquals(PictureSize(720, 1280, 90), size(rotation = 90))
        assertEquals(PictureSize(720, 1280, 270), size(rotation = -90))
        assertEquals(PictureSize(1280, 720, 180), size(rotation = 180))
        // Pixels that aren't square.
        assertEquals(PictureSize(1024, 576, 0), size(w = 720, h = 576, ratio = 64f / 45f))
    }

    @Test
    fun aVideoOfUnknownSizeIsStillAVideo() {
        assertEquals(PictureSize(0, 0, 0), size(w = -1, h = -1))
    }

    @Test
    fun coverImagesAreNotVideo() {
        assertNull(size(mime = "image/jpeg"))
        assertNull(size(mime = "video/mjpeg"))
        assertNull(size(mime = null))
    }

    private val limit = BufferLimit(maxBytes = 100, minAheadUs = 30)

    @Test
    fun loadingStopsWhenFullAndWaitsForRoom() {
        assertTrue(limit.allowsLoading(99, 1_000))
        assertFalse(limit.allowsLoading(100, 1_000))
        assertFalse(limit.allowsLoading(80, 1_000))
        assertTrue(limit.allowsLoading(75, 1_000))
        assertTrue(limit.allowsLoading(99, 1_000))
    }

    /** What was already played can fill the limit by itself, and playback must go on. */
    @Test
    fun aFullBufferNeverStarvesPlayback() {
        assertFalse(limit.allowsLoading(200, 30))
        assertTrue(limit.allowsLoading(200, 29))
    }
}
