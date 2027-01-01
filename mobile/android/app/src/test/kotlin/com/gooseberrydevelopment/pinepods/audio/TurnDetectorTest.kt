package com.gooseberrydevelopment.pinepods.audio

import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.sin
import org.junit.Assert.assertEquals
import org.junit.Test

class TurnDetectorTest {
    private val g = 9.81

    /** The angle of the screen: 0 is up, 90 upright, 180 down. Holds each for a time, moving there in another. */
    private class Move(val to: Int, val moving: Double, val held: Double)

    private fun turns(start: Int, vararg moves: Move, heldFirst: Double = 1.0, noise: (Double) -> Double = { 0.0 }): Int {
        val detector = TurnDetector()
        var count = 0
        var ms = 1_000L
        fun sample(degrees: Double) {
            val z = g * cos(degrees * PI / 180) + noise(ms / 1_000.0)
            if (detector.add(ms, z.toFloat())) count++
            ms += 20
        }
        repeat((heldFirst * 50).toInt()) { sample(start.toDouble()) }
        var at = start
        for (move in moves) {
            val steps = (move.moving * 50).toInt()
            for (i in 1..steps) sample(at + (move.to - at) * i / steps.toDouble())
            repeat((move.held * 50).toInt()) { sample(move.to.toDouble()) }
            at = move.to
        }
        return count
    }

    @Test
    fun turnedOverEitherWayAtAnySpeed() {
        for (seconds in listOf(0.15, 0.3, 0.8, 1.5, 3.0)) {
            assertEquals("$seconds", 1, turns(0, Move(180, seconds, 1.0)))
            assertEquals("$seconds", 1, turns(180, Move(0, seconds, 1.0)))
        }
    }

    @Test
    fun theNewSideIsWhereTheNextTurnStarts() {
        assertEquals(1, turns(0, Move(180, 0.5, 5.0)))
        assertEquals(2, turns(0, Move(180, 0.5, 1.0), Move(0, 0.5, 1.0)))
    }

    @Test
    fun turnedBackAtOnceIsNoTurn() {
        assertEquals(0, turns(0, Move(180, 0.3, 0.2), Move(0, 0.3, 1.0)))
        assertEquals(0, turns(180, Move(0, 0.3, 0.2), Move(180, 0.3, 1.0)))
    }

    @Test
    fun lookingAtTheScreenIsNoTurn() {
        assertEquals(0, turns(0, Move(70, 0.5, 3.0), Move(0, 0.5, 2.0)))
        assertEquals(0, turns(0, Move(100, 0.5, 8.0), Move(0, 0.5, 2.0)))
        assertEquals(0, turns(180, Move(120, 0.5, 1.0), Move(180, 0.5, 2.0)))
    }

    @Test
    fun uprightOrInAPocketToFlatIsNoTurn() {
        assertEquals(0, turns(90, Move(180, 0.5, 2.0)))
        assertEquals(0, turns(90, Move(0, 0.5, 2.0)))
        // Lay screen up a while ago, then went into a pocket.
        assertEquals(0, turns(0, Move(90, 0.5, 6.0), Move(180, 0.5, 2.0)))
    }

    @Test
    fun aPhoneThatSettlesLaterCanStillBeTurned() {
        assertEquals(1, turns(90, Move(0, 0.5, 1.0), Move(180, 0.5, 1.0)))
        // It lay there too briefly to know the side.
        assertEquals(0, turns(0, Move(180, 0.3, 1.0), heldFirst = 0.3))
    }

    @Test
    fun aShakeIsNoTurn() {
        for (peak in listOf(15.0, 30.0)) {
            assertEquals(0, turns(0, Move(0, 0.1, 3.0), noise = { peak * sin(2 * PI * 4 * it) }))
        }
    }

    /** Lying still or turned, the shake detector has nothing to say at any sensitivity. */
    @Test
    fun aTurnIsNoShake() {
        for (sensitivity in ShakeDetector.Sensitivity.entries) for (seconds in listOf(0.15, 0.3, 0.8, 3.0)) {
            val detector = ShakeDetector(sensitivity)
            for (i in 0 until 250) {
                val angle = PI * ((i - 50) / (seconds * 50)).coerceIn(0.0, 1.0)
                val shaken = detector.add(1_000L + i * 20, (g * sin(angle)).toFloat(), 0f, (g * cos(angle)).toFloat())
                assertEquals("$sensitivity $seconds", false, shaken)
            }
        }
    }
}
