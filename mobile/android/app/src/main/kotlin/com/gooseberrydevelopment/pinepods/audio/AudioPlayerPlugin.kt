package com.gooseberrydevelopment.pinepods.audio

import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.util.Log
import android.view.WindowManager
import com.gooseberrydevelopment.pinepods.network.ServerConnection
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.embedding.engine.plugins.activity.ActivityAware
import io.flutter.embedding.engine.plugins.activity.ActivityPluginBinding
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.MethodChannel.MethodCallHandler
import io.flutter.plugin.common.MethodChannel.Result
import io.flutter.view.TextureRegistry

class AudioPlayerPlugin : FlutterPlugin, MethodCallHandler, ActivityAware {
    private lateinit var methodChannel: MethodChannel
    private var clipPreview: ClipPreview? = null
    private lateinit var eventChannel: EventChannel
    private lateinit var nativeLogChannel: MethodChannel
    private lateinit var eventStreamHandler: AudioEventStreamHandler
    private var context: Context? = null
    private var mediaService: PinepodsMediaService? = null
    private var serviceBound = false
    private var textures: TextureRegistry? = null
    private var picture: TextureRegistry.SurfaceProducer? = null
    private var activity: Activity? = null
    private var watching = false

    companion object {
        private const val TAG = "AudioPlayerPlugin"
        private const val METHOD_CHANNEL = "com.pinepods/audio_player"
        private const val EVENT_CHANNEL = "com.pinepods/audio_events"
        private const val NATIVE_LOG_CHANNEL = "com.pinepods/native_logs"

        // Singleton reference for logging from anywhere
        private var logChannelInstance: MethodChannel? = null

        fun logToFlutter(level: String, tag: String, message: String) {
            logChannelInstance?.invokeMethod("log", mapOf(
                "level" to level,
                "tag" to tag,
                "message" to message
            ))
        }
    }

    private val serviceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val binder = service as PinepodsMediaService.LocalBinder
            mediaService = binder.getService()
            mediaService?.setEventStreamHandler(eventStreamHandler)
            mediaService?.setVideoSurface(picture?.surface)
            mediaService?.onWatchingChanged = { watching ->
                this@AudioPlayerPlugin.watching = watching
                updateKeepScreenOn()
            }

            // Initialize media library session for Android Auto / CarPlay browsing
            mediaService?.initializeMediaLibrarySession(methodChannel)

            serviceBound = true
            Log.d(TAG, "Media service connected and media library session initialized")
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            mediaService = null
            serviceBound = false
            Log.d(TAG, "Media service disconnected")
        }
    }

    override fun onAttachedToEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        context = binding.applicationContext
        textures = binding.textureRegistry

        methodChannel = MethodChannel(binding.binaryMessenger, METHOD_CHANNEL)
        methodChannel.setMethodCallHandler(this)

        eventStreamHandler = AudioEventStreamHandler()
        eventChannel = EventChannel(binding.binaryMessenger, EVENT_CHANNEL)
        eventChannel.setStreamHandler(eventStreamHandler)

        ServerConnection.attach(binding.binaryMessenger)
        clipPreview = ClipPreview(binding.binaryMessenger) { mediaService?.newPreviewPlayer() }

        // Set up native log channel for forwarding Android logs to Flutter
        nativeLogChannel = MethodChannel(binding.binaryMessenger, NATIVE_LOG_CHANNEL)
        logChannelInstance = nativeLogChannel

        Log.d(TAG, "AudioPlayerPlugin attached to engine")
        logToFlutter("INFO", TAG, "AudioPlayerPlugin attached to engine - native logging active")

        // Bound with the engine, not the activity: the engine also runs without
        // UI for Android Auto, and outlives the activity.
        val intent = Intent(context, PinepodsMediaService::class.java)
        context?.bindService(intent, serviceConnection, Context.BIND_AUTO_CREATE)
        Log.d(TAG, "Binding to media service")
    }

    override fun onDetachedFromEngine(binding: FlutterPlugin.FlutterPluginBinding) {
        clipPreview?.dispose()
        clipPreview = null
        detachVideo()
        textures = null
        if (serviceBound) {
            mediaService?.onWatchingChanged = null
            mediaService?.tryShake(null)
            mediaService?.stopShake()
            context?.unbindService(serviceConnection)
            serviceBound = false
        }
        methodChannel.setMethodCallHandler(null)
        eventChannel.setStreamHandler(null)
        context = null
        Log.d(TAG, "AudioPlayerPlugin detached from engine")
    }

    override fun onAttachedToActivity(binding: ActivityPluginBinding) {
        // The service is bound in onAttachedToEngine
        activity = binding.activity
        updateKeepScreenOn()
    }

    override fun onDetachedFromActivityForConfigChanges() {
        // Don't unbind during config changes
        activity = null
    }

    override fun onReattachedToActivityForConfigChanges(binding: ActivityPluginBinding) {
        activity = binding.activity
        updateKeepScreenOn()
    }

    override fun onDetachedFromActivity() {
        // Stay bound: the engine (and Android Auto browsing) outlives the activity
        activity = null
    }

    /** The screen stays on while a video plays on it. */
    private fun updateKeepScreenOn() {
        val window = activity?.window ?: return
        if (watching) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    /** A texture showing the video of whatever the player is playing. */
    private fun attachVideo(): Map<String, Any>? {
        val producer = picture ?: textures?.createSurfaceProducer(TextureRegistry.SurfaceLifecycle.resetInBackground)?.also { created ->
            picture = created
            created.setCallback(object : TextureRegistry.SurfaceProducer.Callback {
                override fun onSurfaceAvailable() {
                    if (picture === created) mediaService?.setVideoSurface(created.surface)
                }

                override fun onSurfaceCleanup() {
                    if (picture === created) mediaService?.setVideoSurface(null)
                }
            })
        } ?: return null
        mediaService?.setVideoSurface(producer.surface)
        return mapOf("textureId" to producer.id(), "turnsFrames" to producer.handlesCropAndRotation())
    }

    private fun detachVideo() {
        val producer = picture ?: return
        picture = null
        mediaService?.setVideoSurface(null)
        producer.release()
    }

    private fun shakeOptions(call: MethodCall): ShakeOptions? = call.argument<String>("sensitivity")?.let {
        ShakeOptions(ShakeDetector.Sensitivity.of(it), call.argument<Boolean>("turns") ?: false)
    }

    override fun onMethodCall(call: MethodCall, result: Result) {
        if (mediaService == null) {
            result.error("SERVICE_NOT_READY", "Media service is not ready", null)
            return
        }

        try {
            when (call.method) {
                "playEpisode" -> {
                    val url = call.argument<String>("url")
                    val startPosition = call.argument<Int>("startPosition") ?: 0
                    val isLocal = call.argument<Boolean>("isLocal") ?: false
                    val metadata = call.argument<Map<String, Any>>("metadata")

                    if (url != null) {
                        // Playback options ride along so the episode starts with
                        // them rather than switching a moment after it begins.
                        mediaService?.let { service ->
                            call.argument<Double>("speed")?.let { service.setPlaybackSpeed(it.toFloat()) }
                            call.argument<Boolean>("trimSilence")?.let { service.setTrimSilence(it) }
                            call.argument<Boolean>("volumeBoost")?.let { service.setVolumeBoost(it) }
                            call.argument<Boolean>("pauseForInterruptions")?.let { service.setPauseForInterruptions(it) }
                            val forwardMs = call.argument<Int>("forwardMs")
                            val backwardMs = call.argument<Int>("backwardMs")
                            if (forwardMs != null && backwardMs != null) {
                                service.setSkipIntervals(forwardMs.toLong(), backwardMs.toLong())
                            }
                        }
                        mediaService?.playEpisode(url, startPosition, isLocal, metadata)
                        result.success(null)
                    } else {
                        result.error("INVALID_ARGS", "URL is required", null)
                    }
                }

                "play" -> {
                    mediaService?.play()
                    result.success(null)
                }

                "pause" -> {
                    val shake = shakeOptions(call)
                    if (shake == null) mediaService?.pause() else mediaService?.pauseForSleep(shake)
                    result.success(null)
                }

                "stop" -> {
                    val shake = shakeOptions(call)
                    if (shake == null) mediaService?.stop() else mediaService?.stopForSleep(shake)
                    result.success(null)
                }

                "hasShakeSensor" -> result.success(mediaService?.hasShakeSensor() ?: false)

                "watchShake" -> {
                    val fadeInMs = (call.argument<Int>("fadeInMs") ?: 0).toLong()
                    val endsInMs = (call.argument<Int>("endsInMs") ?: 0).toLong()
                    shakeOptions(call)?.let { mediaService?.watchShake(it, fadeInMs, endsInMs) }
                    result.success(null)
                }

                "stopShake" -> {
                    mediaService?.stopShake()
                    result.success(null)
                }

                "tryShake" -> {
                    mediaService?.tryShake(shakeOptions(call))
                    result.success(null)
                }

                "isCarConnected" -> {
                    result.success(PinepodsLibrarySessionCallback.isCarConnected)
                }

                "appReady" -> {
                    PinepodsMediaService.dartReady = true
                    mediaService?.onDartReady()
                    result.success(null)
                }

                "refreshCarBrowse" -> {
                    mediaService?.notifyBrowseContentChanged()
                    result.success(null)
                }

                "seek" -> {
                    val position = call.argument<Int>("position")
                    if (position != null) {
                        mediaService?.seek(position)
                        result.success(null)
                    } else {
                        result.error("INVALID_ARGS", "Position is required", null)
                    }
                }

                "fastForward" -> {
                    val milliseconds = call.argument<Int>("milliseconds") ?: 30000
                    mediaService?.fastForward(milliseconds)
                    result.success(null)
                }

                "rewind" -> {
                    val milliseconds = call.argument<Int>("milliseconds") ?: 10000
                    mediaService?.rewind(milliseconds)
                    result.success(null)
                }

                "setPlaybackSpeed" -> {
                    val speed = call.argument<Double>("speed")
                    if (speed != null) {
                        mediaService?.setPlaybackSpeed(speed.toFloat())
                        result.success(null)
                    } else {
                        result.error("INVALID_ARGS", "Speed is required", null)
                    }
                }

                "setTrimSilence" -> {
                    val enabled = call.argument<Boolean>("enabled") ?: false
                    mediaService?.setTrimSilence(enabled)
                    result.success(null)
                }

                "setAdSkipSegments" -> {
                    val raw = call.argument<List<Map<String, Double>>>("segments") ?: emptyList()
                    val segments = raw.mapNotNull { s ->
                        val start = s["start"]
                        val end = s["end"]
                        if (start != null && end != null) Pair(start, end) else null
                    }
                    mediaService?.setAdSkipSegments(segments)
                    result.success(null)
                }

                "setVolume" -> {
                    val volume = call.argument<Double>("volume") ?: 1.0
                    mediaService?.setVolume(volume.toFloat())
                    result.success(null)
                }

                "setVolumeBoost" -> {
                    val enabled = call.argument<Boolean>("enabled") ?: false
                    mediaService?.setVolumeBoost(enabled)
                    result.success(null)
                }

                "setPauseForInterruptions" -> {
                    val enabled = call.argument<Boolean>("enabled") ?: true
                    mediaService?.setPauseForInterruptions(enabled)
                    result.success(null)
                }

                "setNextEpisodeExpected" -> {
                    mediaService?.nextEpisodeExpected = call.argument<Boolean>("expected") ?: true
                    result.success(null)
                }

                "setSkipIntervals" -> {
                    val forwardMs = (call.argument<Int>("forwardMs") ?: 30000).toLong()
                    val backwardMs = (call.argument<Int>("backwardMs") ?: 10000).toLong()
                    mediaService?.setSkipIntervals(forwardMs, backwardMs)
                    result.success(null)
                }

                "attachVideo" -> result.success(attachVideo())

                "detachVideo" -> {
                    detachVideo()
                    result.success(null)
                }

                "setPrecisePosition" -> {
                    mediaService?.setPrecisePosition(call.argument<Boolean>("enabled") ?: false)
                    result.success(null)
                }

                "getPosition" -> {
                    val position = mediaService?.getCurrentPosition() ?: 0
                    result.success(position)
                }

                "getDuration" -> {
                    val duration = mediaService?.getDuration() ?: 0
                    result.success(duration)
                }

                // Android Auto / CarPlay browsing methods
                // These will be handled by delegating to Flutter's repository
                "getSubscriptions",
                "getPodcastEpisodes",
                "getDownloads",
                "getQueue",
                "getRecent",
                "playFromMediaId",
                "search" -> {
                    // These methods are handled by MediaBrowserHelper which will call
                    // back to Flutter via method channel - just acknowledge receipt
                    result.success(null)
                }

                else -> {
                    result.notImplemented()
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "Error handling method call: ${call.method}", e)
            result.error("EXCEPTION", e.message, e.toString())
        }
    }
}
