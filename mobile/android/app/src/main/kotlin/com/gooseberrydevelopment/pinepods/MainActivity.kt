package com.gooseberrydevelopment.pinepods

import android.content.Context
import android.content.Intent
import android.os.Bundle
import com.gooseberrydevelopment.pinepods.audio.PinepodsMediaService
import com.gooseberrydevelopment.pinepods.download.DownloadsPlugin
import com.gooseberrydevelopment.pinepods.widget.OpenPlayerPlugin
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine

class MainActivity: FlutterActivity() {
    // Shared with the media service, so it isn't destroyed with the activity.
    override fun provideFlutterEngine(context: Context): FlutterEngine = PinepodsEngine.obtain(context)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        DownloadsPlugin.onIntent(intent)
        // An activity Android brings back gets the intent it once started with.
        if (savedInstanceState == null) OpenPlayerPlugin.onIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        DownloadsPlugin.onIntent(intent)
        OpenPlayerPlugin.onIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        PinepodsMediaService.appVisible = true
    }

    override fun onStop() {
        super.onStop()
        PinepodsMediaService.appVisible = false
        OpenPlayerPlugin.forget()
    }
}
