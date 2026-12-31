package com.gooseberrydevelopment.pinepods.widget

import com.gooseberrydevelopment.pinepods.widget.WidgetProgress.HIDDEN
import com.gooseberrydevelopment.pinepods.widget.WidgetProgress.STEPS
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WidgetProgressTest {
    private fun draw(step: Int, drawn: Int, since: Long = 0, atOnce: Boolean = false) =
        WidgetProgress.shouldDraw(step, drawn, since, atOnce)

    private fun save(step: Int, saved: Int, since: Long = 0, atOnce: Boolean = false) =
        WidgetProgress.shouldSave(step, saved, since, atOnce)

    @Test
    fun theStepFollowsThePosition() {
        assertEquals(0, WidgetProgress.step(0, 3_600_000))
        assertEquals(STEPS / 2, WidgetProgress.step(1_800_000, 3_600_000))
        assertEquals(STEPS - 1, WidgetProgress.step(3_599_000, 3_600_000))
        assertEquals(STEPS, WidgetProgress.step(3_600_000, 3_600_000))
    }

    @Test
    fun aPositionOutsideTheEpisodeStaysOnTheBar() {
        assertEquals(0, WidgetProgress.step(-500, 60_000))
        assertEquals(STEPS, WidgetProgress.step(61_000, 60_000))
    }

    @Test
    fun noBarWithoutALength() {
        assertEquals(HIDDEN, WidgetProgress.step(30_000, 0))
        assertEquals(HIDDEN, WidgetProgress.step(30_000, -1))
    }

    @Test
    fun drawsOnlyWhatMoved() {
        assertFalse(draw(5, 5, since = 600_000, atOnce = true))
        assertFalse(draw(6, 5, since = 9_999))
        assertTrue(draw(6, 5, since = 10_000))
        assertTrue(draw(6, 5, atOnce = true))
        // Back, after a rewind.
        assertTrue(draw(4, 5, atOnce = true))
    }

    @Test
    fun theBarComesAndGoesAtOnce() {
        assertTrue(draw(0, HIDDEN))
        assertTrue(draw(HIDDEN, 120))
        assertFalse(draw(HIDDEN, HIDDEN, since = 600_000, atOnce = true))
    }

    @Test
    fun savesLessOften() {
        assertFalse(save(6, 5, since = 59_999))
        assertTrue(save(6, 5, since = 60_000))
        assertTrue(save(6, 5, atOnce = true))
        assertTrue(save(HIDDEN, 5))
        assertFalse(save(5, 5, since = 600_000, atOnce = true))
    }

    /** Looking every second, an episode of any length costs few redraws. */
    @Test
    fun fewRedrawsForAWholeEpisode() {
        for (minutes in listOf(1L, 10L, 60L, 600L)) {
            val duration = minutes * 60_000
            var drawn = HIDDEN
            var drawnAt = 0L
            var draws = 0
            for (now in 0..duration step 1_000) {
                val step = WidgetProgress.step(now, duration)
                if (!draw(step, drawn, now - drawnAt)) continue
                drawn = step
                drawnAt = now
                draws++
            }
            assertTrue("$minutes min: $draws", draws <= minOf(STEPS + 1L, duration / 10_000 + 1))
            assertEquals(STEPS, drawn)
        }
    }
}
