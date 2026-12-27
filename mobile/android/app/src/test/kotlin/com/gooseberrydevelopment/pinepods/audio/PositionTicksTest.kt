package com.gooseberrydevelopment.pinepods.audio

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PositionTicksTest {
    private fun delay(visible: Boolean = false, precise: Boolean = false, trimming: Boolean = false, ad: Long? = null) =
        PositionTicks.delayMs(visible, precise, trimming, ad)

    @Test
    fun looksEverySecondOnlyWhenItMatters() {
        assertEquals(10_000, delay())
        assertEquals(1_000, delay(visible = true))
        assertEquals(1_000, delay(precise = true))
        assertEquals(1_000, delay(trimming = true))
    }

    @Test
    fun anAdIsMetAsItStarts() {
        assertEquals(4_020, delay(ad = 4_000))
        assertEquals(520, delay(visible = true, ad = 500))
        // Further off than the next look: that one works it out again.
        assertEquals(10_000, delay(ad = 60_000))
        assertEquals(1_000, delay(visible = true, ad = 4_000))
        assertTrue(delay(ad = -5) > 0)
    }

    /** Playing an hour with the screen off, at any speed, no ad is entered by more than the margin. */
    @Test
    fun adsAreSkippedPreciselyInTheBackground() {
        for (speed in listOf(0.5, 1.0, 1.75, 3.0)) {
            val ads = listOf(33_333L, 700_001L, 709_000L, 3_000_123L)
            var position = 0.0
            var looks = 0
            val late = mutableMapOf<Long, Double>()
            while (position < 3_600_000) {
                looks++
                ads.filter { position >= it && it !in late }.forEach { late[it] = position - it }
                val next = ads.firstOrNull { it > position }?.let { ((it - position) / speed).toLong() }
                position += delay(ad = next) * speed
            }
            assertEquals(ads.toSet(), late.keys)
            assertTrue("at $speed: $late", late.values.all { it <= 25 * speed })
            assertTrue("$looks looks", looks <= 3600 / 10 / speed + 10)
        }
    }
}
