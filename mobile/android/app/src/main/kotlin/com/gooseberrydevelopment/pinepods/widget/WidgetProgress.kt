package com.gooseberrydevelopment.pinepods.widget

/**
 * How far the widget's progress bar is, and when moving it is worth it: every change goes
 * through the launcher, so small ones wait.
 */
internal object WidgetProgress {
    const val STEPS = 200

    /** No bar: nothing loaded, a live stream, or the length isn't known. */
    const val HIDDEN = -1

    const val DRAW_EVERY_MS = 10_000L
    const val SAVE_EVERY_MS = 60_000L

    /** [durationMs] is 0 for a live stream or an unknown length. */
    fun step(positionMs: Long, durationMs: Long): Int {
        if (durationMs <= 0) return HIDDEN
        return (positionMs.coerceIn(0, durationMs) * STEPS / durationMs).toInt()
    }

    /** [atOnce] is for a pause or a seek; playback itself moves the bar at a slow pace. */
    fun shouldDraw(step: Int, drawn: Int, sinceDrawnMs: Long, atOnce: Boolean): Boolean =
        step != drawn && (atOnce || step == HIDDEN || drawn == HIDDEN || sinceDrawnMs >= DRAW_EVERY_MS)

    /** Saved for when the process is killed, less often than it's drawn. */
    fun shouldSave(step: Int, saved: Int, sinceSavedMs: Long, atOnce: Boolean): Boolean =
        step != saved && (atOnce || step == HIDDEN || saved == HIDDEN || sinceSavedMs >= SAVE_EVERY_MS)
}
