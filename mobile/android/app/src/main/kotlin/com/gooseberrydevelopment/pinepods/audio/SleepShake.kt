package com.gooseberrydevelopment.pinepods.audio

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.PowerManager
import android.os.SystemClock
import android.os.VibrationAttributes
import android.os.VibrationEffect
import android.os.Vibrator
import android.util.Log
import androidx.annotation.RequiresApi

/** What counts as a shake. [turns]: turning the phone over does too. */
internal class ShakeOptions(val sensitivity: ShakeDetector.Sensitivity, val turns: Boolean)

/**
 * "Shake to continue" around the end of a sleep timer. The accelerometer is only on during the
 * fade-out, for [WINDOW_MS] after the timer paused, and while the sleep timer menu is open.
 * Main thread only.
 *
 * [canContinue] has the last word during the fade-out. [onShake] is called once per timer, with
 * the [position] to go back to: where the fade started, or null to go on from here. That is for a
 * movement that began while there was still sound, even if the timer paused before it was a shake.
 * [onExpired] is called when the window after the pause ends by itself.
 */
internal class SleepShake(
    private val context: Context,
    private val handler: Handler,
    private val canContinue: () -> Boolean,
    private val position: () -> Long,
    private val onShake: (fadeStartMs: Long?) -> Unit,
    private val onExpired: () -> Unit,
) {
    private enum class Phase { OFF, FADING, PAUSED }

    private val sensors = context.getSystemService(Context.SENSOR_SERVICE) as SensorManager
    private val audio = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val shakes = ShakeDetector(ShakeDetector.Sensitivity.MEDIUM)
    private val turns = TurnDetector()
    private var countTurns = false
    private var phase = Phase.OFF
    private var from = 0L
    private var until = 0L
    private var listening = false

    // Read from the player: speed and trimmed silence make it more than the seconds that passed.
    private var fadeStart: Long? = null
    private val markFade = Runnable { fadeStart = position() }

    // The phone may sleep as soon as playback pauses, and then no shake arrives.
    private var wakeLock: PowerManager.WakeLock? = null

    /** The menu is open: shakes only vibrate. */
    private var trying = false
    private var visible = false
    private var triedAt = 0L

    val windowOpen get() = phase == Phase.PAUSED

    private val timeout = Runnable {
        val expired = windowOpen
        stop()
        if (expired) onExpired()
    }

    private val listener = object : SensorEventListener {
        override fun onSensorChanged(event: SensorEvent) {
            val (x, y, z) = event.values
            val time = event.timestamp / 1_000_000
            val shaken = shakes.add(time, x, y, z)
            val turned = turns.add(time, z) && countTurns
            if (shaken || turned) noticed()
        }

        override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}
    }

    private val unplugged = object : AudioDeviceCallback() {
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
            if (windowOpen && removed.any { it.isSink }) timeout.run()
        }
    }

    private fun accelerometer(): Sensor? =
        sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER, true)
            ?: sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER)

    val available get() = accelerometer() != null

    fun setOptions(options: ShakeOptions) {
        shakes.sensitivity = options.sensitivity
        countTurns = options.turns
    }

    /** The fade-out starts in [fadeInMs] and the timer ends in [endsInMs]. */
    fun watchFade(fadeInMs: Long, endsInMs: Long) {
        start(Phase.FADING, fadeInMs, endsInMs + FADE_MARGIN_MS)
        fadeStart = null
        if (fadeInMs > 0) handler.postDelayed(markFade, fadeInMs) else markFade.run()
    }

    /** Playback went somewhere else, so the fade-out now starts from there. */
    fun movedTo(positionMs: Long) {
        if (phase == Phase.FADING && fadeStart != null) fadeStart = positionMs
    }

    /** The sleep timer paused playback just now. */
    fun openWindow() {
        if (phase != Phase.FADING) fadeStart = null
        start(Phase.PAUSED, 0, WINDOW_MS)
        if (!listening) return stop()
        val lock = wakeLock ?: (context.getSystemService(Context.POWER_SERVICE) as PowerManager)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "pinepods:shake")
            .apply { setReferenceCounted(false) }
            .also { wakeLock = it }
        lock.acquire(WINDOW_MS + LOCK_MARGIN_MS)
        audio.registerAudioDeviceCallback(unplugged, handler)
    }

    private fun start(next: Phase, fromMs: Long, untilMs: Long) {
        // The sensor stays on from the fade to the pause, so a movement across the two counts.
        end()
        val now = SystemClock.elapsedRealtime()
        phase = next
        from = now + fromMs
        until = now + untilMs
        handler.postDelayed(timeout, untilMs)
        updateSensor()
    }

    /** No more shakes for this timer. The menu can still be trying them. */
    fun stop() {
        end()
        updateSensor()
    }

    private fun end() {
        if (windowOpen) audio.unregisterAudioDeviceCallback(unplugged)
        phase = Phase.OFF
        handler.removeCallbacks(timeout)
        handler.removeCallbacks(markFade)
        wakeLock?.let { if (it.isHeld) it.release() }
    }

    fun setTrying(on: Boolean) {
        trying = on
        updateSensor()
    }

    fun setVisible(on: Boolean) {
        visible = on
        updateSensor()
    }

    fun release() {
        trying = false
        stop()
    }

    private fun updateSensor() {
        val wanted = phase != Phase.OFF || (trying && visible)
        if (wanted == listening) return
        if (wanted) {
            shakes.reset()
            turns.reset()
            val sensor = accelerometer() ?: return
            listening = sensors.registerListener(listener, sensor, SAMPLE_US, handler)
        } else {
            sensors.unregisterListener(listener)
            listening = false
        }
        Log.d(TAG, "Accelerometer ${if (listening) "on" else "off"}")
    }

    private fun noticed() {
        val now = SystemClock.elapsedRealtime()
        if (trying && visible) {
            // A shake that also turns the phone over is one movement.
            if (now - triedAt < TRY_AGAIN_MS) return
            triedAt = now
            return vibrate()
        }
        if (now !in from..until) return
        if (phase == Phase.FADING && !canContinue()) return
        val beganAt = now - shakes.movedForMs
        val goBackTo = fadeStart.takeIf { windowOpen && beganAt > from + REACTION_MS }
        stop()
        vibrate()
        onShake(goBackTo)
    }

    private fun vibrate() {
        @Suppress("DEPRECATION")
        val vibrator = context.getSystemService(Context.VIBRATOR_SERVICE) as Vibrator
        when {
            Build.VERSION.SDK_INT >= 33 -> vibrator.vibrate(
                gentle(vibrator),
                // Also works in battery saver.
                VibrationAttributes.createForUsage(VibrationAttributes.USAGE_HARDWARE_FEEDBACK),
            )
            Build.VERSION.SDK_INT >= 26 -> @Suppress("DEPRECATION") vibrator.vibrate(
                gentle(vibrator),
                AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION).build(),
            )
            else -> @Suppress("DEPRECATION") vibrator.vibrate(VIBRATE_MS)
        }
    }

    /** Just enough to feel in the hand, for someone who is nearly asleep. */
    @RequiresApi(26)
    private fun gentle(vibrator: Vibrator): VibrationEffect = VibrationEffect.createOneShot(
        VIBRATE_MS,
        if (vibrator.hasAmplitudeControl()) VIBRATE_STRENGTH else VibrationEffect.DEFAULT_AMPLITUDE,
    )

    private companion object {
        const val TAG = "SleepShake"
        const val WINDOW_MS = 30_000L
        const val LOCK_MARGIN_MS = 1_000L

        /** Someone who starts moving this soon after the pause was still listening. */
        const val REACTION_MS = 1_000L
        const val TRY_AGAIN_MS = 1_000L

        /** The app ends the watch itself; this is for when it can't. */
        const val FADE_MARGIN_MS = 5_000L
        const val SAMPLE_US = 20_000
        const val VIBRATE_MS = 60L

        /** Out of 255. */
        const val VIBRATE_STRENGTH = 70
    }
}
