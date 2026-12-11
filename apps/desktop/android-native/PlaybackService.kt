package ru.vernoda.homelibrary.nativeaudio

import android.net.Uri
import android.os.Handler
import android.os.Looper
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import app.tauri.plugin.JSObject

// The native library is loaded by the Rust/Tauri process before a token can exist.
// No automatic playback or re-creation of a selection after a process restart.
object AudioCheckpoint {
    external fun save(token: String, sequence: Long, position: Long, duration: Long): Boolean
}

class PlaybackService : MediaSessionService() {
    companion object {
        // Accessed only from the main looper by the in-process Rust bridge.
        internal var instance: PlaybackService? = null
            private set
        private val checkpointWorker = Executors.newSingleThreadExecutor()
    }
    private lateinit var player: ExoPlayer
    private lateinit var session: MediaSession
    private val handler = Handler(Looper.getMainLooper())
    private var token: String? = null
    private var sequence = 0L
    private var lastError: String? = null
    private val saving = AtomicBoolean(false)
    private var dirty = false
    private var pending: Snapshot? = null
    private data class Snapshot(val token: String, val sequence: Long, val position: Long, val duration: Long)

    private val tick = object : Runnable {
        override fun run() {
            if (player.isPlaying || dirty) enqueueCheckpoint()
            handler.postDelayed(this, 2500)
        }
    }

    override fun onCreate() {
        super.onCreate()
        player = ExoPlayer.Builder(this).build()
        player.setAudioAttributes(
            AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_SPEECH).build(), true
        )
        player.setHandleAudioBecomingNoisy(true)
        player.setWakeMode(C.WAKE_MODE_LOCAL)
        player.addListener(object : Player.Listener {
            override fun onIsPlayingChanged(isPlaying: Boolean) { dirty = true; enqueueCheckpoint() }
            override fun onPositionDiscontinuity(oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int) {
                dirty = true
                enqueueCheckpoint()
            }
            override fun onPlaybackStateChanged(playbackState: Int) { dirty = true; enqueueCheckpoint() }
            override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
                lastError = error.errorCodeName
                dirty = true
            }
        })
        session = MediaSession.Builder(this, player).setCallback(object : MediaSession.Callback {
            // External transport controls may pause/play/seek the current item,
            // but only the Rust-verified private source can create a selection.
            override fun onAddMediaItems(
                mediaSession: MediaSession, controller: MediaSession.ControllerInfo, mediaItems: List<MediaItem>
            ): ListenableFuture<List<MediaItem>> = Futures.immediateFailedFuture(SecurityException("Use HomeLibrary to select audio"))
        }).build()
        instance = this
        handler.postDelayed(tick, 2500)
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession = session

    private fun snapshot(): Snapshot? {
        val key = token ?: return null
        if (player.currentMediaItem?.mediaId != key) return null
        val duration = player.duration
        val position = player.currentPosition
        if (duration == C.TIME_UNSET || duration <= 0 || position < 0 || position > duration) return null
        return Snapshot(key, ++sequence, position, duration)
    }

    // One writer in flight and one coalesced latest snapshot. Never block the
    // main looper on the Rust database, including system transport controls.
    private fun enqueueCheckpoint() {
        val snap = snapshot() ?: return
        pending = snap
        dirty = false
        drain()
    }
    private fun drain() {
        if (!saving.compareAndSet(false, true)) return
        val snap = pending
        pending = null
        if (snap == null) { saving.set(false); return }
        checkpointWorker.execute {
            val ok = try { AudioCheckpoint.save(snap.token, snap.sequence, snap.position, snap.duration) }
                     catch (_: Exception) { false } catch (_: LinkageError) { false }
            handler.post {
                saving.set(false)
                if (!ok && token == snap.token) dirty = true
                drain()
            }
        }
    }

    internal fun open(path: String, title: String, key: String, position: Long): JSObject {
        val root = File(applicationInfo.dataDir).canonicalFile
        val file = File(path).canonicalFile
        require(file.path.startsWith(root.path + File.separator) && file.isFile)
        require(key.length == 36 && position >= 0)
        // Rust flushes and invalidates the previous selection before calling.
        token = null
        player.pause()
        player.clearMediaItems()
        sequence = 0
        pending = null
        lastError = null
        token = key
        player.setMediaItem(
            MediaItem.Builder().setMediaId(key).setUri(Uri.fromFile(file))
                .setMediaMetadata(MediaMetadata.Builder().setTitle(title).build()).build(), position
        )
        player.prepare()
        return status()
    }
    internal fun control(action: String, position: Long): JSObject {
        require(token != null)
        if (action != "status" && action != "pause" && action != "close" && lastError != null)
            throw IllegalStateException(lastError)
        when (action) {
            "play" -> { if (player.playbackState == Player.STATE_ENDED) player.seekTo(0); player.play() }
            "pause", "close" -> player.pause()
            "seek" -> {
                require(player.duration > 0 && position in 0..player.duration)
                player.seekTo(position)
            }
            "status" -> Unit
            else -> throw IllegalArgumentException("Invalid audio action")
        }
        val result = status()
        if (action == "close") {
            token = null
            pending = null
            player.clearMediaItems()
        } else if (action == "pause" || action == "seek") enqueueCheckpoint()
        return result
    }
    private fun status(): JSObject {
        val snap = snapshot()
        val key = token ?: throw IllegalStateException("No audio selected")
        return JSObject().apply {
            put("token", key)
            put("sequence", snap?.sequence ?: 0L)
            put("position_ms", snap?.position ?: org.json.JSONObject.NULL)
            put("duration_ms", snap?.duration ?: org.json.JSONObject.NULL)
            put("playing", player.playWhenReady && player.playbackState != Player.STATE_ENDED)
            put("ended", player.playbackState == Player.STATE_ENDED)
            put("error", lastError ?: org.json.JSONObject.NULL)
        }
    }

    override fun onDestroy() {
        handler.removeCallbacks(tick)
        // Best effort final sample; the periodic commits do not rely on onDestroy.
        enqueueCheckpoint()
        instance = null
        session.release()
        player.release()
        super.onDestroy()
    }
}
