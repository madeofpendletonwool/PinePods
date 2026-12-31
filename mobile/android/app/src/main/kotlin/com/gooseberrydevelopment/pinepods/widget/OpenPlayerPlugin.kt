package com.gooseberrydevelopment.pinepods.widget

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import com.gooseberrydevelopment.pinepods.MainActivity
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel

/** Tells the app to show the full-screen player after a tap on the widget or the playback notification. */
class OpenPlayerPlugin : FlutterPlugin, MethodChannel.MethodCallHandler {
    private var channel: MethodChannel? = null

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel = MethodChannel(binding.binaryMessenger, "com.pinepods/open_player").also {
            it.setMethodCallHandler(this)
        }
        instance = this
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        channel?.setMethodCallHandler(null)
        channel = null
        instance = null
        listening = false
    }

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "takeRequest" -> {
                result.success(requested)
                requested = false
                listening = true
            }
            else -> result.notImplemented()
        }
    }

    companion object {
        private const val ACTION_OPEN = "com.pinepods.OPEN_PLAYER"
        private const val REQUEST_CODE = 1
        private var instance: OpenPlayerPlugin? = null

        // The app's page is there and hears about a tap at once.
        private var listening = false

        // A tap from before that; the page asks for it when it starts.
        private var requested = false

        /**
         * Opens the app with the player showing. It carries nothing else and never touches
         * playback. With a file picker, say, on top of the app, the activity that's there
         * comes forward; a second one would take the engine away from it.
         */
        fun pendingIntent(context: Context): PendingIntent = PendingIntent.getActivity(
            context, REQUEST_CODE,
            Intent(context, MainActivity::class.java).setAction(ACTION_OPEN)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or
                    Intent.FLAG_ACTIVITY_REORDER_TO_FRONT),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        /** Called with every new intent the activity gets; only a tap to see the player matters here. */
        fun onIntent(intent: Intent?) {
            if (intent?.action != ACTION_OPEN) return
            // Reopened from Recents: Android hands out the old intent again.
            if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
            if (listening) instance?.channel?.invokeMethod("openPlayer", null) else requested = true
        }

        /** The app was left, so a tap nobody asked about is out of date. */
        fun forget() {
            requested = false
        }
    }
}
