package ru.vernoda.homelibrary.nativeaudio

import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.media3.common.PlaybackParameters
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
    external fun next(token: String, sequence: Long, duration: Long): Array<String>?
    external fun observe(token: String, sequence: Long, start: Long, end: Long, duration: Long, elapsed: Long, speed: Long): Boolean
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
    private var hasNext = false
    internal var transitioning = false
        private set
    private var destroyed = false
    internal fun hasSelection(): Boolean = token != null && !destroyed
    private var sequence = 0L
    private var observationSequence = 0L
    private data class Observation(val token: String, val at: Long, val position: Long, val duration: Long, val speed: Long)
    private var observation: Observation? = null
    private val observing = AtomicBoolean(false)
    private var lastError: String? = null
    private var sleepDeadline: Long? = null
    private val saving = AtomicBoolean(false)
    private var dirty = false
    private var pending: Snapshot? = null
    private data class Snapshot(val token: String, val sequence: Long, val position: Long, val duration: Long)

    private val tick = object : Runnable {
        override fun run() {
            expireSleep()
            observePlayback()
            if (!transitioning && (player.isPlaying || dirty)) enqueueCheckpoint()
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
            override fun onIsPlayingChanged(isPlaying: Boolean) { observation = null; dirty = true; enqueueCheckpoint() }
            override fun onPositionDiscontinuity(oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int) {
                observation = null
                dirty = true
                enqueueCheckpoint()
            }
            override fun onPlaybackStateChanged(playbackState: Int) {
                observation = null
                dirty = true
                if (playbackState == Player.STATE_ENDED) {
                    // Defer until the current Media3 event has completed.
                    handler.post { advanceIfEnded() }
                } else enqueueCheckpoint()
            }
            override fun onPlaybackParametersChanged(playbackParameters: PlaybackParameters) { observation = null }
            override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
                observation = null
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

    // elapsedRealtime includes screen-off and device sleep; the playing
    // service holds Media3's local wake lock. No WebView timer is needed.
    private val sleepAction = Runnable { expireSleep() }
    private fun setSleep(minutes: Long) {
        require(minutes in listOf(0L, 5L, 10L, 15L, 30L, 45L, 60L))
        setSleepRemaining(if (minutes == 0L) null else minutes * 60_000L)
    }
    private fun setSleepRemaining(ms: Long?) {
        require(ms == null || ms in 0L..3_600_000L)
        handler.removeCallbacks(sleepAction)
        sleepDeadline = ms?.let { SystemClock.elapsedRealtime() + it }
        sleepDeadline?.let { handler.postDelayed(sleepAction, (it - SystemClock.elapsedRealtime()).coerceAtLeast(0L)) }
    }
    private fun expireSleep() {
        val deadline = sleepDeadline ?: return
        if (SystemClock.elapsedRealtime() >= deadline) {
            setSleep(0)
            player.pause()
            dirty = true
            enqueueCheckpoint()
        }
    }

    // Native clock includes screen-off playback. Reset on every Media3
    // discontinuity/state/rate change, including external transport controls.
    // One observation in flight; on congestion drop evidence, never bridge it.
    private fun observePlayback() {
        val key = token
        if (key == null || destroyed || transitioning || !player.isPlaying ||
            player.currentMediaItem?.mediaId != key || player.duration <= 0 ||
            player.currentPosition !in 0..player.duration) {
            observation = null
            return
        }
        val current = Observation(key, SystemClock.elapsedRealtime(), player.currentPosition,
            player.duration, (player.playbackParameters.speed * 100f).toLong())
        val previous = observation
        observation = current
        if (previous == null || previous.token != key || previous.duration != current.duration ||
            previous.speed != current.speed) return
        val elapsed = current.at - previous.at
        val delta = current.position - previous.position
        if (elapsed !in 100L..4000L || delta <= 0 || !observing.compareAndSet(false, true)) return
        val seq = ++observationSequence
        checkpointWorker.execute {
            try { AudioCheckpoint.observe(key, seq, previous.position, current.position, current.duration, elapsed, current.speed) }
            catch (_: Exception) {} catch (_: LinkageError) {}
            finally { observing.set(false) }
        }
    }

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
        if (transitioning || destroyed) return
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
                if (!destroyed) drain()
            }
        }
    }

    private fun advanceIfEnded() {
        if (destroyed || transitioning || lastError != null || player.playbackState != Player.STATE_ENDED) return
        expireSleep()
        if (!hasNext || !player.playWhenReady) { enqueueCheckpoint(); return }
        val snap = snapshot() ?: return
        transitioning = true
        pending = null
        checkpointWorker.execute {
            val result = try { AudioCheckpoint.next(snap.token, snap.sequence, snap.duration) }
                         catch (_: Exception) { null } catch (_: LinkageError) { null }
            handler.post {
                if (destroyed || token != snap.token) return@post
                try {
                    if (result == null || result.size != 5 || result[0] == "error") {
                        hasNext = false
                        lastError = result?.getOrNull(1) ?: "Unable to advance audiobook"
                        player.pause()
                    } else {
                        // Retain absolute deadline and actual native playback rate.
                        // A system pause or expired timer during verification wins.
                        expireSleep()
                        val continuePlaying = player.playWhenReady
                        install(result[0], result[1], result[2], result[3].toLong(), result[4].toBooleanStrict())
                        if (continuePlaying) player.play()
                    }
                } catch (_: Exception) {
                    hasNext = false
                    lastError = "Unable to prepare next audiobook chapter"
                    player.pause()
                    // Rust may already have committed the intended next cursor.
                    // Stop the failed service so reopening can restore it.
                    stopSelf()
                } finally {
                    transitioning = false
                    dirty = true
                    enqueueCheckpoint()
                }
            }
        }
    }

    internal fun open(path: String, title: String, key: String, position: Long, next: Boolean, speed: Long, sleep: Long?): JSObject {
        require(!transitioning)
        require(speed in listOf(50L, 75L, 100L, 125L, 150L, 175L, 200L, 250L, 300L))
        setSleepRemaining(sleep)
        player.playbackParameters = PlaybackParameters(speed.toFloat() / 100f, 1f)
        install(path, title, key, position, next)
        return status()
    }
    private fun install(path: String, title: String, key: String, position: Long, next: Boolean) {
        val root = File(applicationInfo.dataDir).canonicalFile
        val file = File(path).canonicalFile
        require(file.path.startsWith(root.path + File.separator) && file.isFile)
        require(key.length == 36 && position >= 0)
        // Rust flushes and invalidates the previous selection before calling.
        token = null
        player.pause()
        player.clearMediaItems()
        sequence = 0
        observationSequence = 0
        observation = null
        pending = null
        lastError = null
        hasNext = next
        token = key
        player.setMediaItem(
            MediaItem.Builder().setMediaId(key).setUri(Uri.fromFile(file))
                .setMediaMetadata(MediaMetadata.Builder().setTitle(title).build()).build(), position
        )
        player.prepare()
    }
    internal fun control(action: String, position: Long): JSObject {
        require(!transitioning && token != null)
        expireSleep()
        if (action != "status" && action != "pause" && action != "close" && lastError != null)
            throw IllegalStateException(lastError)
        when (action) {
            "play" -> { observation = null; if (player.playbackState == Player.STATE_ENDED) player.seekTo(0); player.play() }
            "pause", "close" -> { observation = null; player.pause() }
            "seek" -> {
                require(player.duration > 0 && position in 0..player.duration)
                observation = null
                player.seekTo(position)
            }
            "speed" -> {
                require(position in listOf(50L, 75L, 100L, 125L, 150L, 175L, 200L, 250L, 300L))
                observation = null
                player.playbackParameters = PlaybackParameters(position.toFloat() / 100f, 1f)
            }
            "sleep" -> setSleep(position)
            "status" -> Unit
            else -> throw IllegalArgumentException("Invalid audio action")
        }
        val result = status()
        if (action == "close") {
            setSleep(0)
            hasNext = false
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
            put("speed_percent", (player.playbackParameters.speed * 100f).toLong())
            put("sleep_remaining_ms", sleepDeadline?.let { (it - SystemClock.elapsedRealtime()).coerceAtLeast(0L) } ?: org.json.JSONObject.NULL)
            put("error", lastError ?: org.json.JSONObject.NULL)
        }
    }

    override fun onDestroy() {
        handler.removeCallbacks(tick)
        handler.removeCallbacks(sleepAction)
        // Best effort final sample; the periodic commits do not rely on onDestroy.
        enqueueCheckpoint()
        destroyed = true
        pending = null
        instance = null
        session.release()
        player.release()
        super.onDestroy()
    }
}
