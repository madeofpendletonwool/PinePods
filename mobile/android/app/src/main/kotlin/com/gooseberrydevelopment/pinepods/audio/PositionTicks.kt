package com.gooseberrydevelopment.pinepods.audio

/**
 * How long the service waits before looking at the playhead again.
 *
 * Every look wakes the main thread and the app's Dart code. That is worth it each second
 * while someone can see the position, but not with the screen off (#794).
 */
internal object PositionTicks {
    const val FINE_MS = 1_000L
    const val BACKGROUND_MS = 10_000L

    /** Lands a look just past the start of an ad rather than just before it. */
    private const val AD_MARGIN_MS = 20L

    /**
     * [msToNextAd] is the real time until the next ad to skip starts, if there is one.
     * Trimming silence moves the playhead faster than the clock, by an amount only
     * looking can tell, so it always needs [FINE_MS].
     */
    fun delayMs(visible: Boolean, precise: Boolean, trimmingSilence: Boolean, msToNextAd: Long?): Long {
        val interval = if (visible || precise || trimmingSilence) FINE_MS else BACKGROUND_MS
        if (msToNextAd == null) return interval
        return minOf(interval, msToNextAd.coerceAtLeast(0) + AD_MARGIN_MS)
    }
}
