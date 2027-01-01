package com.gooseberrydevelopment.pinepods.audio

import com.gooseberrydevelopment.pinepods.audio.ShakeDetector.Sensitivity
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.sin
import org.junit.Assert.assertEquals
import org.junit.Test

class ShakeDetectorTest {
    private val g = 9.81

    /** Plays [motion] (seconds to m/s², gravity included) at 50 Hz after a second of lying still. */
    private fun shakes(sensitivity: Sensitivity, seconds: Double, motion: (Double) -> Triple<Double, Double, Double>): Int {
        val detector = ShakeDetector(sensitivity)
        var count = 0
        var ms = 1_000L
        while (ms < 2_000 + seconds * 1_000) {
            val t = (ms - 2_000) / 1_000.0
            val (x, y, z) = if (t < 0) motion(0.0) else motion(t)
            if (detector.add(ms, x.toFloat(), y.toFloat(), z.toFloat())) count++
            ms += 20
        }
        return count
    }

    private fun noticed(seconds: Double, motion: (Double) -> Triple<Double, Double, Double>) =
        Sensitivity.entries.filter { shakes(it, seconds, motion) > 0 }

    /** Sideways on top of gravity, starting from rest. */
    private fun shake(peak: Double, hz: Double) =
        { t: Double -> Triple(peak * sin(2 * PI * hz * t), 0.0, g) }

    @Test
    fun aHarderShakeIsNeededAtALowerSensitivity() {
        val all = Sensitivity.entries.toList()
        for (hz in listOf(3.0, 4.0, 5.0)) {
            assertEquals("$hz", all, noticed(1.5, shake(28.0, hz)))
            assertEquals("$hz", listOf(Sensitivity.MEDIUM, Sensitivity.HIGH), noticed(1.5, shake(15.0, hz)))
            assertEquals("$hz", listOf(Sensitivity.HIGH), noticed(1.5, shake(6.5, hz)))
            assertEquals("$hz", emptyList<Sensitivity>(), noticed(1.5, shake(3.5, hz)))
        }
    }

    @Test
    fun theDirectionOfTheShakeDoesNotMatter() {
        val push = { t: Double -> 20 * sin(2 * PI * 4 * t) }
        assertEquals(1, shakes(Sensitivity.MEDIUM, 1.0) { Triple(0.0, 0.0, g + push(it)) })
        assertEquals(1, shakes(Sensitivity.MEDIUM, 1.0) { Triple(push(it) * 0.6, push(it) * 0.6, -g + push(it) * 0.5) })
    }

    @Test
    fun oneOrTwoThrowsAreNoShake() {
        assertEquals(emptyList<Sensitivity>(), noticed(2.0) { if (it < 0.5) shake(30.0, 2.0)(it) else Triple(0.0, 0.0, g) })
    }

    @Test
    fun turningOverInBedIsNoShake() {
        // Under the pillow or in a hand: half a turn in 0.4 to 2 seconds, with a bump at the end.
        for (seconds in listOf(0.4, 0.8, 2.0)) {
            assertEquals("$seconds", emptyList<Sensitivity>(), noticed(seconds + 1) { t ->
                val angle = PI * (t / seconds).coerceAtMost(1.0)
                val after = t - seconds
                val bump = if (after < 0) 0.0 else 12 * exp(-after / 0.05) * cos(2 * PI * 12 * after)
                Triple(g * sin(angle), 0.0, g * cos(angle) + bump)
            })
        }
    }

    @Test
    fun pickingThePhoneUpIsNoShake() {
        assertEquals(emptyList<Sensitivity>(), noticed(2.0) { t ->
            val tilt = PI / 3 * t.coerceAtMost(1.0)
            val lift = if (t < 0.6) 8 * sin(2 * PI * t / 0.6) else 0.0
            Triple(0.0, g * sin(tilt), g * cos(tilt) + lift)
        })
    }

    @Test
    fun aKnockOnTheTableIsNoShake() {
        for (hz in listOf(8.0, 15.0, 23.0)) {
            // Two knocks, each ringing out within a fraction of a second.
            assertEquals("$hz", emptyList<Sensitivity>(), noticed(1.5) { t ->
                val since = if (t < 0.4) t else t - 0.4
                Triple(0.0, 0.0, g + 40 * exp(-since / 0.04) * cos(2 * PI * hz * since))
            })
        }
    }

    @Test
    fun walkingIsNoShakeAtMedium() {
        for (stepsPerSecond in listOf(1.6, 2.0, 2.4)) {
            // Up to 2.2 g as the heel lands, never less than weightless in between, and some sway.
            val trace = { t: Double ->
                val step = sin(2 * PI * stepsPerSecond * t)
                val up = if (step > 0) 12 * step * step else -5 * abs(step)
                Triple(3 * sin(PI * stepsPerSecond * t), 0.0, g + up)
            }
            assertEquals(0, shakes(Sensitivity.LOW, 20.0, trace))
            assertEquals(0, shakes(Sensitivity.MEDIUM, 20.0, trace))
        }
    }

    @Test
    fun aGapInTheReadingsStartsAfresh() {
        val detector = ShakeDetector(Sensitivity.HIGH)
        // The same pushes, but too far apart to belong together.
        for (i in 0 until 20) assertEquals(false, detector.add(1_000L + i * 600, if (i % 2 == 0) 20f else -20f, 0f, 9.8f))
    }

    @Test
    fun anUnknownNameIsMedium() {
        assertEquals(Sensitivity.HIGH, Sensitivity.of("high"))
        assertEquals(Sensitivity.MEDIUM, Sensitivity.of("?"))
        assertEquals(Sensitivity.MEDIUM, Sensitivity.of(null))
    }

    @Test
    fun tellsWhenTheMovementBegan() {
        /** How long the phone was moved for, by the time the shake was noticed. */
        fun movedFor(motion: (Double) -> Triple<Double, Double, Double>): Long {
            val detector = ShakeDetector(Sensitivity.MEDIUM)
            for (ms in 1_000L..10_000L step 20) {
                val (x, y, z) = motion(ms / 1_000.0 - 2)
                if (detector.add(ms, x.toFloat(), y.toFloat(), z.toFloat())) return detector.movedForMs
            }
            return -1
        }
        fun side(peak: Double, t: Double) = Triple(peak * sin(2 * PI * 4 * t), 0.0, g)
        val still = Triple(0.0, 0.0, g)

        val atOnce = movedFor { t -> if (t < 0) still else side(20.0, t) }
        assertEquals("$atOnce", true, atOnce in 350..1_000)
        // Two seconds too light, then harder.
        val lightFirst = movedFor { t -> if (t < 0) still else side(if (t < 2) 7.0 else 20.0, t) }
        assertEquals("$lightFirst", true, lightFirst in 2_350..3_000)
        // Picked up, held still, and only then shaken.
        val later = movedFor { t -> if (t < 0 || t in 0.5..3.0) still else side(if (t < 1) 7.0 else 20.0, t) }
        assertEquals("$later", true, later in 350..1_000)
    }
}
