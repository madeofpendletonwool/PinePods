package com.gooseberrydevelopment.pinepods.audio

import kotlin.math.sqrt

/**
 * Tells a shake from everything else a phone goes through at night.
 *
 * A shake throws the phone back and forth: a push one way, then the other, several times within
 * a second. Turning over or picking the phone up is one or two pushes. A knock on the table rings
 * for a moment only. Walking pushes up hard, but down never harder than gravity.
 */
internal class ShakeDetector(var sensitivity: Sensitivity) {
    /** How hard each push has to be, in m/s² without gravity. */
    enum class Sensitivity(val push: Float) {
        LOW(17f), MEDIUM(11f), HIGH(4.5f);

        companion object {
            fun of(name: String?) = entries.firstOrNull { it.name.equals(name, ignoreCase = true) } ?: MEDIUM
        }
    }

    private val gravity = FloatArray(3)
    private val push = FloatArray(3)
    private val pushes = ArrayDeque<Long>()
    private var lastSample = 0L
    private var movingSince = 0L
    private var lastMoved = 0L

    /**
     * How long the phone has been moved about by now, pauses for breath included. A shake takes a
     * while to be one: this tells when it began, also if it was too light at first.
     */
    val movedForMs get() = if (lastMoved == 0L) 0L else lastSample - movingSince

    fun reset() {
        lastSample = 0
        lastMoved = 0
        pushes.clear()
    }

    /** One accelerometer reading, gravity included. True when it completes a shake. */
    fun add(timeMs: Long, x: Float, y: Float, z: Float): Boolean {
        val dt = timeMs - lastSample
        if (lastSample == 0L || dt > MAX_GAP_MS) {
            reset()
            lastSample = timeMs
            gravity[0] = x; gravity[1] = y; gravity[2] = z
            return false
        }
        if (dt <= 0) return false
        lastSample = timeMs

        // Gravity is what stays the same.
        val share = dt / (GRAVITY_MS + dt)
        gravity[0] += share * (x - gravity[0])
        gravity[1] += share * (y - gravity[1])
        gravity[2] += share * (z - gravity[2])
        val ax = x - gravity[0]
        val ay = y - gravity[1]
        val az = z - gravity[2]
        val size = sqrt(ax * ax + ay * ay + az * az)
        if (size >= MOVING) {
            if (lastMoved == 0L || timeMs - lastMoved > CALM_MS) movingSince = timeMs
            lastMoved = timeMs
        }
        if (size < sensitivity.push) return false

        while (pushes.isNotEmpty() && timeMs - pushes.first() > WITHIN_MS) pushes.removeFirst()
        if (pushes.isNotEmpty()) {
            val along = (ax * push[0] + ay * push[1] + az * push[2]) / size
            if (along > OPPOSITE || timeMs - pushes.last() < MIN_TURN_MS) return false
        }
        push[0] = ax / size; push[1] = ay / size; push[2] = az / size
        pushes.addLast(timeMs)
        if (pushes.size < PUSHES || timeMs - pushes.first() < MIN_SHAKE_MS) return false
        pushes.clear()
        return true
    }

    private companion object {
        /** Pushes back and forth that make a shake, so one fewer changes of direction. */
        const val PUSHES = 5
        const val WITHIN_MS = 1_000L

        /** A knock has rung out before this. */
        const val MIN_SHAKE_MS = 350L

        /** Faster changes than a hand can make are ringing. */
        const val MIN_TURN_MS = 50L

        /** Cosine of the angle to the last push: more than 120 degrees is the other way. */
        const val OPPOSITE = -0.5f
        const val GRAVITY_MS = 500f

        /** In m/s²: more than a phone that lies still or is held, less than any shake. */
        const val MOVING = 2.5f
        const val CALM_MS = 1_000L
        const val MAX_GAP_MS = 500L
    }
}
