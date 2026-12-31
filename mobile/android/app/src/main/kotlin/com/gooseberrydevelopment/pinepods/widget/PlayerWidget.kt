package com.gooseberrydevelopment.pinepods.widget

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapShader
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Shader
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.view.View
import android.widget.RemoteViews
import androidx.core.content.ContextCompat
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.gooseberrydevelopment.pinepods.R
import com.gooseberrydevelopment.pinepods.audio.PinepodsMediaService
import com.google.common.util.concurrent.MoreExecutors
import com.gooseberrydevelopment.pinepods.network.ServerConnection
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

/**
 * Home-screen player widget. The media service pushes what's playing through
 * [PlayerWidget.update]; the buttons come back here and act through a
 * MediaController, like any other controller, so play with nothing loaded
 * resumes through the session's playback resumption.
 */
class PlayerWidgetProvider : AppWidgetProvider() {

    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        PlayerWidget.render(context)
    }

    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            PlayerWidget.ACTION_PLAY_PAUSE, PlayerWidget.ACTION_REWIND, PlayerWidget.ACTION_FORWARD ->
                control(context, intent.action!!)
            else -> super.onReceive(context, intent)
        }
    }

    private fun control(context: Context, action: String) {
        val pending = goAsync()
        val app = context.applicationContext
        val token = SessionToken(app, ComponentName(app, PinepodsMediaService::class.java))
        val future = MediaController.Builder(app, token).buildAsync()
        val main = Handler(Looper.getMainLooper())
        var finished = false
        fun finish(controller: MediaController?) {
            if (finished) return
            finished = true
            controller?.release()
            pending.finish()
        }
        future.addListener({
            val controller = try {
                future.get()
            } catch (e: Exception) {
                Log.w(TAG, "Could not reach the player", e)
                finish(null)
                return@addListener
            }
            when (action) {
                PlayerWidget.ACTION_REWIND -> {
                    if (controller.currentMediaItem != null) controller.seekBack()
                    finish(controller)
                }
                PlayerWidget.ACTION_FORWARD -> {
                    if (controller.currentMediaItem != null) controller.seekForward()
                    finish(controller)
                }
                else -> if (controller.playWhenReady && controller.currentMediaItem != null &&
                    controller.playbackState != androidx.media3.common.Player.STATE_ENDED) {
                    controller.pause()
                    finish(controller)
                } else {
                    // With nothing loaded the app starts first and picks the
                    // episode, so stay connected until it plays (or gives up).
                    controller.addListener(object : androidx.media3.common.Player.Listener {
                        override fun onIsPlayingChanged(isPlaying: Boolean) {
                            if (isPlaying) finish(controller)
                        }
                    })
                    controller.play()
                    main.postDelayed({ finish(controller) }, RESUME_WAIT_MS)
                }
            }
        }, MoreExecutors.directExecutor())
    }

    private companion object {
        const val TAG = "PlayerWidget"
        const val RESUME_WAIT_MS = 40_000L
    }
}

object PlayerWidget {
    const val ACTION_PLAY_PAUSE = "com.gooseberrydevelopment.pinepods.widget.PLAY_PAUSE"
    const val ACTION_REWIND = "com.gooseberrydevelopment.pinepods.widget.REWIND"
    const val ACTION_FORWARD = "com.gooseberrydevelopment.pinepods.widget.FORWARD"

    private const val TAG = "PlayerWidget"
    private const val PREFS = "pinepods_widget"
    private const val ART_SIZE_PX = 256

    data class State(
        val title: String?,
        val subtitle: String?,
        val artworkUri: String?,
        val isPlaying: Boolean,
    )

    // What the running service last reported. Null after a process start, when
    // the saved state is shown as paused.
    private var live: State? = null
    private var artUri: String? = null
    private var art: Bitmap? = null

    // How far the bar is (see WidgetProgress), null until it's known in this process.
    private var step: Int? = null
    private var drawnStep = WidgetProgress.HIDDEN
    private var drawnAt = 0L
    private var savedStep = WidgetProgress.HIDDEN
    private var savedAt = 0L
    private val artLoader = Executors.newSingleThreadExecutor()

    /**
     * Called by the media service whenever what's playing changes. [durationMs] is 0
     * for a live stream or while the length isn't known.
     */
    fun update(context: Context, reported: State, positionMs: Long = 0, durationMs: Long = 0) {
        // Nothing loaded (stopped, or the queue ran out): keep showing the
        // last episode, paused, so play picks up from there.
        val state = if (reported.title == null && reported.artworkUri == null) {
            (live ?: saved(context)).copy(isPlaying = false)
        } else {
            step = WidgetProgress.step(positionMs, durationMs)
            reported
        }
        if (state == live) {
            moveBar(context, atOnce = !state.isPlaying)
            return
        }
        live = state
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("title", state.title)
            .putString("subtitle", state.subtitle)
            .putString("artwork", state.artworkUri)
            .putInt("progress", currentStep(context))
            .apply()
        markSaved(currentStep(context))
        render(context)
    }

    /** Called while playing, and [atOnce] after a seek. */
    fun progress(context: Context, positionMs: Long, durationMs: Long, atOnce: Boolean) {
        // Not before the episode itself was reported.
        if (live == null) return
        step = WidgetProgress.step(positionMs, durationMs)
        moveBar(context, atOnce)
    }

    private fun moveBar(context: Context, atOnce: Boolean) {
        val step = currentStep(context)
        val now = SystemClock.elapsedRealtime()
        if (WidgetProgress.shouldSave(step, savedStep, now - savedAt, atOnce)) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putInt("progress", step).apply()
            markSaved(step)
        }
        if (!WidgetProgress.shouldDraw(step, drawnStep, now - drawnAt, atOnce)) return
        markDrawn(step)
        val app = context.applicationContext
        val manager = AppWidgetManager.getInstance(app)
        val ids = placed(app, manager)
        if (ids.isEmpty()) return
        // Just the bar, so the cover isn't sent again.
        manager.partiallyUpdateAppWidget(ids,
            RemoteViews(app.packageName, R.layout.widget_player).also { showStep(it, step) })
    }

    private fun currentStep(context: Context): Int = step
        ?: context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getInt("progress", WidgetProgress.HIDDEN).also { step = it }

    private fun markSaved(step: Int) {
        savedStep = step
        savedAt = SystemClock.elapsedRealtime()
    }

    private fun markDrawn(step: Int) {
        drawnStep = step
        drawnAt = SystemClock.elapsedRealtime()
    }

    private fun showStep(views: RemoteViews, step: Int) {
        val hidden = step == WidgetProgress.HIDDEN
        views.setViewVisibility(R.id.widget_progress, if (hidden) View.GONE else View.VISIBLE)
        if (!hidden) views.setProgressBar(R.id.widget_progress, WidgetProgress.STEPS, step, false)
    }

    private fun placed(app: Context, manager: AppWidgetManager): IntArray =
        manager.getAppWidgetIds(ComponentName(app, PlayerWidgetProvider::class.java))

    /** Draws every placed widget from the latest state. */
    fun render(context: Context) {
        val app = context.applicationContext
        val manager = AppWidgetManager.getInstance(app)
        val ids = placed(app, manager)
        if (ids.isEmpty()) return
        val state = live ?: saved(app)
        loadArtIfNeeded(app, state.artworkUri)
        manager.updateAppWidget(ids, views(app, state))
        markDrawn(currentStep(app))
    }

    private fun saved(context: Context): State {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return State(prefs.getString("title", null), prefs.getString("subtitle", null),
            prefs.getString("artwork", null), isPlaying = false)
    }

    private fun views(context: Context, state: State): RemoteViews {
        val views = RemoteViews(context.packageName, R.layout.widget_player)
        views.setTextViewText(R.id.widget_title, state.title ?: context.getString(R.string.widget_nothing_playing))
        views.setTextViewText(R.id.widget_subtitle, state.subtitle ?: context.getString(R.string.widget_name))

        val bitmap = art.takeIf { artUri == state.artworkUri && state.artworkUri != null }
        if (bitmap != null) {
            views.setImageViewBitmap(R.id.widget_art, bitmap)
        } else {
            views.setImageViewResource(R.id.widget_art, R.mipmap.ic_launcher)
        }

        views.setImageViewResource(R.id.widget_play,
            if (state.isPlaying) R.drawable.ic_widget_pause else R.drawable.ic_widget_play)
        views.setContentDescription(R.id.widget_play, context.getString(
            if (state.isPlaying) R.string.widget_pause else R.string.widget_play))

        showStep(views, currentStep(context))

        views.setOnClickPendingIntent(R.id.widget_play, control(context, ACTION_PLAY_PAUSE, 1))
        views.setOnClickPendingIntent(R.id.widget_rewind, control(context, ACTION_REWIND, 2))
        views.setOnClickPendingIntent(R.id.widget_forward, control(context, ACTION_FORWARD, 3))
        val open = if (state.title != null) OpenPlayerPlugin.pendingIntent(context) else launch(context)
        open?.let { views.setOnClickPendingIntent(R.id.widget_root, it) }
        return views
    }

    /** Opens the app the way its icon does. */
    private fun launch(context: Context): PendingIntent? =
        context.packageManager.getLaunchIntentForPackage(context.packageName)?.let {
            PendingIntent.getActivity(
                context, 0, it, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        }

    private fun control(context: Context, action: String, requestCode: Int): PendingIntent =
        PendingIntent.getBroadcast(
            context, requestCode,
            Intent(context, PlayerWidgetProvider::class.java).setAction(action),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

    private fun loadArtIfNeeded(context: Context, uri: String?) {
        if (uri == artUri) return
        artUri = uri
        art = null
        if (uri == null) return
        val radius = context.resources.getDimension(R.dimen.widget_art_radius)
        artLoader.execute {
            val bitmap = try {
                loadArt(context, uri)?.let { rounded(it, radius) }
            } catch (e: Exception) {
                Log.w(TAG, "Could not load widget artwork", e)
                null
            }
            ContextCompat.getMainExecutor(context).execute {
                if (artUri == uri && bitmap != null) {
                    art = bitmap
                    render(context)
                }
            }
        }
    }

    private fun openArt(uri: String): HttpURLConnection =
        if (ServerConnection.handles(uri)) {
            ServerConnection.open(ServerConnection.route(uri))
        } else {
            (URL(uri).openConnection() as HttpURLConnection).apply {
                connectTimeout = 10_000
                readTimeout = 15_000
                instanceFollowRedirects = true
            }
        }

    private fun loadArt(context: Context, uri: String): Bitmap? {
        val parsed = Uri.parse(uri)
        val bytes = when (parsed.scheme) {
            "http", "https" -> openArt(uri).run {
                try {
                    inputStream.use { it.readBytes() }
                } finally {
                    disconnect()
                }
            }
            "file", "content" -> context.contentResolver.openInputStream(parsed)?.use { it.readBytes() }
            else -> null
        } ?: return null

        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= ART_SIZE_PX && bounds.outHeight / (sample * 2) >= ART_SIZE_PX) {
            sample *= 2
        }
        val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size,
            BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
        val side = minOf(decoded.width, decoded.height)
        val square = Bitmap.createBitmap(decoded, (decoded.width - side) / 2, (decoded.height - side) / 2, side, side)
        return if (side > ART_SIZE_PX) Bitmap.createScaledBitmap(square, ART_SIZE_PX, ART_SIZE_PX, true) else square
    }

    // RemoteViews can't clip an image, so round the corners into the bitmap.
    private fun rounded(source: Bitmap, radiusPx: Float): Bitmap {
        val out = Bitmap.createBitmap(source.width, source.height, Bitmap.Config.ARGB_8888)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            shader = BitmapShader(source, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP)
        }
        // radiusPx is for the 48dp image on screen; scale it to the bitmap.
        val radius = radiusPx * source.width / (48f * android.content.res.Resources.getSystem().displayMetrics.density)
        Canvas(out).drawRoundRect(RectF(0f, 0f, source.width.toFloat(), source.height.toFloat()), radius, radius, paint)
        return out
    }
}
