package com.gooseberrydevelopment.pinepods.download

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.os.Build
import android.os.StatFs
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import com.gooseberrydevelopment.pinepods.MainActivity
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.File

/** What the download queue needs from Android: free space, metered networks and one notification. */
class DownloadsPlugin : FlutterPlugin, MethodChannel.MethodCallHandler {
    private lateinit var context: Context
    private var channel: MethodChannel? = null

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        context = binding.applicationContext
        channel = MethodChannel(binding.binaryMessenger, "com.pinepods/downloads").also {
            it.setMethodCallHandler(this)
        }
        instance = this
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel?.setMethodCallHandler(null)
        channel = null
        instance = null
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "space" -> result.success(space(call.argument<String>("path")))
            "isMetered" -> result.success(
                (context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager).isActiveNetworkMetered
            )
            "notify" -> {
                notify(
                    call.argument<String>("channel") ?: "Downloads",
                    call.argument<String>("title").orEmpty(),
                    call.argument<String>("text").orEmpty(),
                    call.argument<Int>("progress"),
                )
                result.success(null)
            }
            "clearNotification" -> {
                NotificationManagerCompat.from(context).cancel(NOTIFICATION_ID)
                result.success(null)
            }
            "openedFromNotification" -> {
                result.success(openDownloads)
                openDownloads = false
            }
            else -> result.notImplemented()
        }
    }

    /** The folder may not exist yet, so ask about the nearest one that does. */
    private fun space(path: String?): Map<String, Long>? {
        var dir: File? = path?.let(::File)
        while (dir != null && !dir.exists()) dir = dir.parentFile
        return try {
            StatFs((dir ?: return null).path).let { mapOf("free" to it.availableBytes, "total" to it.totalBytes) }
        } catch (e: IllegalArgumentException) {
            null
        }
    }

    private fun notify(channelName: String, title: String, text: String, progress: Int?) {
        val manager = NotificationManagerCompat.from(context)
        if (!manager.areNotificationsEnabled()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            manager.createNotificationChannel(
                NotificationChannel(
                    CHANNEL_ID, channelName, NotificationManager.IMPORTANCE_LOW
                )
            )
        }
        val open = PendingIntent.getActivity(
            context, 0,
            Intent(context, MainActivity::class.java).setAction(ACTION_OPEN)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(if (progress == null) android.R.drawable.stat_sys_download_done else android.R.drawable.stat_sys_download)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(open)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setAutoCancel(progress == null)
        if (progress != null) {
            // Goes away by itself if the app is killed and nobody updates it any more.
            builder.setProgress(1000, progress, false).setCategory(NotificationCompat.CATEGORY_PROGRESS)
                .setTimeoutAfter(10 * 60 * 1000L)
        }
        try {
            manager.notify(NOTIFICATION_ID, builder.build())
        } catch (e: SecurityException) {
            // Notifications were just turned off.
        }
    }

    companion object {
        private const val CHANNEL_ID = "downloads"
        private const val NOTIFICATION_ID = 7240
        private const val ACTION_OPEN = "com.pinepods.OPEN_DOWNLOADS"
        private var instance: DownloadsPlugin? = null
        private var openDownloads = false

        /** Called with every intent the activity gets; only the notification's matters here. */
        fun onIntent(intent: Intent?) {
            if (intent?.action != ACTION_OPEN) return
            intent.action = Intent.ACTION_MAIN
            openDownloads = true
            instance?.channel?.invokeMethod("openDownloads", null)
        }
    }
}
