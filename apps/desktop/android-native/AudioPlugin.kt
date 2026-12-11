package ru.vernoda.homelibrary.nativeaudio

import android.app.Activity
import android.content.ComponentName
import android.os.Handler
import android.os.Looper
import android.media.MediaMetadataRetriever
import java.io.File
import java.util.concurrent.Executors
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.google.common.util.concurrent.ListenableFuture

@InvokeArg
class AudioArgs {
    var path: String = ""
    var title: String = ""
    var token: String = ""
    var position: Long = 0
    var action: String = "status"
    var hasNext: Boolean = false
    var speedPercent: Long = 100
    var sleepRemainingMs: Long? = null
}

@TauriPlugin
class AudioPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private val main = Handler(Looper.getMainLooper())
        private val metadataWorker = Executors.newSingleThreadExecutor()
        private var controller: ListenableFuture<MediaController>? = null
    }
    private fun connect(onReady: () -> Unit, onFailure: () -> Unit) {
        val existing = controller
        if (existing != null && existing.isDone) {
            try {
                if (existing.get().isConnected && PlaybackService.instance != null) {
                    onReady()
                    return
                }
            } catch (_: Exception) { }
            MediaController.releaseFuture(existing)
            controller = null
        }
        val context = activity.applicationContext
        val future = controller ?: MediaController.Builder(
            context, SessionToken(context, ComponentName(context, PlaybackService::class.java))
        ).buildAsync().also { controller = it }
        future.addListener({
            try {
                check(future.get().isConnected && PlaybackService.instance != null)
                onReady()
            } catch (_: Exception) {
                if (controller === future) { MediaController.releaseFuture(future); controller = null }
                onFailure()
            }
        }, { command -> main.post(command) })
    }

    @Command
    fun open(invoke: Invoke) {
        main.post {
            try {
                val args = invoke.parseArgs(AudioArgs::class.java)
                connect({
                    try {
                        invoke.resolve(checkNotNull(PlaybackService.instance).open(args.path, args.title, args.token, args.position, args.hasNext, args.speedPercent, args.sleepRemainingMs))
                    } catch (_: Exception) { invoke.reject("Unable to prepare verified audio") }
                }, { invoke.reject("Unable to connect Android media service") })
            } catch (_: Exception) { invoke.reject("Unable to open Android audio") }
        }
    }

    // Only the Rust adapter supplies a verified app-private CAS file.
    // Probe on a worker; never start playback or mutate the active session.
    @Command
    fun duration(invoke: Invoke) {
        metadataWorker.execute {
            try {
                val args = invoke.parseArgs(AudioArgs::class.java)
                val root = File(activity.applicationInfo.dataDir).canonicalFile
                val file = File(args.path).canonicalFile
                require(file.path.startsWith(root.path + File.separator) && file.isFile)
                val retriever = MediaMetadataRetriever()
                try {
                    retriever.setDataSource(file.path)
                    val value = checkNotNull(retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)).toLong()
                    require(value > 0)
                    invoke.resolve(JSObject().apply { put("duration_ms", value) })
                } finally { retriever.release() }
            } catch (_: Exception) { invoke.reject("Audio duration unavailable; cannot validate bookmark") }
        }
    }

    @Command
    fun availability(invoke: Invoke) {
        main.post {
            val result = JSObject()
            result.put("available", PlaybackService.instance?.hasSelection() == true)
            invoke.resolve(result)
        }
    }

    @Command
    fun control(invoke: Invoke) {
        main.post {
            try {
                val args = invoke.parseArgs(AudioArgs::class.java)
                val service = checkNotNull(PlaybackService.instance)
                if (service.transitioning) {
                    invoke.reject("Audio chapter transition in progress")
                    return@post
                }
                val result = service.control(args.action, args.position)
                if (args.action == "close") {
                    controller?.let { MediaController.releaseFuture(it) }
                    controller = null
                    service.stopSelf()
                }
                invoke.resolve(result)
            } catch (_: Exception) { invoke.reject("Android audio session unavailable or command rejected") }
        }
    }
}
