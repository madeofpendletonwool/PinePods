package com.gooseberrydevelopment.pinepods.audio

import kotlin.math.abs

/**
 * Notices a phone being turned over: from lying screen up to lying screen down, or back.
 *
 * Only the pull of gravity through the screen counts, so how fast it is turned makes no
 * difference. Anything in between (upright, in a hand, in a pocket) is neither side.
 */
internal class TurnDetector {
    private var gravity = 0f
    private var lastSample = 0L

    /** The side it last lay on: 1 is screen up, -1 screen down, 0 not known. */
    private var side = 0
    private var facing = 0
    private var facingSince = 0L

    fun reset() {
        lastSample = 0
        side = 0
        facing = 0
    }

    /** One accelerometer reading along the axis out of the screen. True once it has been turned. */
    fun add(timeMs: Long, z: Float): Boolean {
        val dt = timeMs - lastSample
        if (lastSample == 0L || dt > MAX_GAP_MS) {
            reset()
            lastSample = timeMs
            facingSince = timeMs
            gravity = z
            return false
        }
        if (dt <= 0) return false
        lastSample = timeMs
        gravity += dt / (SMOOTH_MS + dt) * (z - gravity)

        val now = if (abs(gravity) < FLAT) 0 else if (gravity > 0) 1 else -1
        if (now != facing) {
            facing = now
            facingSince = timeMs
        }
        val held = timeMs - facingSince
        if (facing == 0) {
            if (held >= FORGET_MS) side = 0
            return false
        }
        if (held < HOLD_MS || facing == side) return false
        val turned = side != 0
        side = facing
        return turned
    }

    private companion object {
        /** Gravity (9.8) through the screen when it lies within about 45 degrees of flat. */
        const val FLAT = 7f
        const val HOLD_MS = 500L

        /** Held upright or put away for this long, lying down again is not a turn. */
        const val FORGET_MS = 4_000L
        const val SMOOTH_MS = 100f
        const val MAX_GAP_MS = 500L
    }
}
