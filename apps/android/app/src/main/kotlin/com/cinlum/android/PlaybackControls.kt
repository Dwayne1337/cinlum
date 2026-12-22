package com.cinlum.android

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import uniffi.cinlum_core.*

import android.os.SystemClock
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.media3.common.Player
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import kotlin.math.abs

internal fun PlaybackSessionInfo.musicQuality(provider: ServerType, quality: AudioQualityPreset?): PlaybackSessionInfo {
    val rate = when (quality) {
        AudioQualityPreset.KBPS128 -> "128000"
        AudioQualityPreset.KBPS192 -> "192000"
        AudioQualityPreset.KBPS320 -> "320000"
        else -> return this
    }
    if (isOffline || provider == ServerType.PLEX) return this
    val url = streamUrl.toHttpUrlOrNull() ?: return this
    if (!url.encodedPath.endsWith("/universal") || "/Audio/" !in url.encodedPath) return this
    return copy(streamUrl = url.newBuilder().setQueryParameter("MaxStreamingBitrate", rate)
        .setQueryParameter("TranscodingContainer", "mp3").setQueryParameter("TranscodingProtocol", "http")
        .setQueryParameter("AudioCodec", "mp3").build().toString())
}

internal class PlaybackControls(private val page: Page.Play) {
    var position by mutableLongStateOf(0)
    var reloadTracks by mutableIntStateOf(0)
    var sleepAt by mutableLongStateOf(0)
    var stopAtEnd by mutableStateOf(false)
    fun trackKey(session: PlaybackSessionInfo) =
        "android:${page.media.serverId.length}:${page.media.serverId}:${page.media.id}:${session.versionId}"
    var queue by mutableStateOf(page.queue)
    var connected by mutableStateOf(page.room != null)

    fun next(model: LibraryModel, next: MediaItem) {
        val minimized = model.minimizedVideo === page
        if ((!minimized && model.navigation.lastOrNull() !== page) || page.room != null) return
        model.playbackStarted(next)
        val following = Page.Play(next, queue = queue.drop(1)).also { it.deadline = sleepAt }
        if (minimized) model.minimizedVideo = following
        else model.navigation[model.navigation.lastIndex] = following
    }

    @Composable
    fun Options(model: LibraryModel, player: Player, dismiss: () -> Unit) {
        if (page.room == null) {
            Text("Sleep timer")
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                listOf(0, 15, 30, 60, -1).forEach { minutes ->
                    TextButton({
                        sleepAt = if (minutes > 0) SystemClock.elapsedRealtime() + minutes * 60000L else 0
                        stopAtEnd = minutes < 0
                        dismiss()
                    }) { Text(when (minutes) { -1 -> "End of media"; 0 -> "Off"; else -> "$minutes min" }) }
                }
            }
        } else {
            val engine = model.engine
            Text("Room " + page.room.formattedCode)
            Row {
                listOf(-250L, 0L, 250L).forEach { offset ->
                    TextButton({
                        val room = engine.wtState()
                        if (room != null && page.room.sameMedia(room))
                            engine.wtSetOffset(if (offset == 0L) 0 else room.localOffsetMs + offset)
                    }) { Text(if (offset == 0L) "Reset" else "$offset ms") }
                }
            }
        }
        if (queue.isNotEmpty()) {
            Text("Up next · ${queue.size}")
            TextButton({ queue = queue.shuffled() }) { Text("Shuffle queue") }
            queue.take(30).forEachIndexed { index, track ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(track.title, Modifier.weight(1f))
                    TextButton({ queue = listOf(track) + queue.filterIndexed { i, _ -> i != index } }) { Text("Play next") }
                    TextButton({ queue = queue.filterIndexed { i, _ -> i != index } }) { Text("Remove") }
                }
            }
        }
        TextButton({ player.volume = if (player.volume == 0f) 1f else 0f; dismiss() }) {
            Text(if (player.volume == 0f) "Unmute" else "Mute")
        }
        if (page.media.serverType == ServerType.PLEX && page.download == null &&
            page.media.mediaType in listOf(MediaType.MOVIE, MediaType.EPISODE)) OnlineSubtitles(model.engine, page.media) {
                reloadTracks++
                dismiss()
            }
    }
}

@Composable
internal fun PlaybackEffects(model: LibraryModel, page: Page.Play, session: PlaybackSessionInfo,
    player: Player, controls: PlaybackControls, pip: Boolean) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val engine = model.engine
    LaunchedEffect(player) { controls.sleepAt = page.deadline }
    LaunchedEffect(player, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (isActive) {
                controls.position = player.currentPosition
                if (controls.sleepAt > 0 && SystemClock.elapsedRealtime() >= controls.sleepAt) {
                    controls.sleepAt = 0
                    player.pause()
                }
                if (model.pairingCode != null) engine.drainRemoteCommands().forEach {
                    when (it) {
                        "play" -> player.play()
                        "pause" -> player.pause()
                        "toggle" -> if (player.playWhenReady) player.pause() else player.play()
                        "seek_forward" -> player.seekForward()
                        "seek_backward" -> player.seekBack()
                    }
                }
                if (player.playbackState == Player.STATE_ENDED && !controls.stopAtEnd && page.room == null) {
                    val next = controls.queue.firstOrNull() ?: session.nextItem?.takeIf { model.settings?.autoPlayNext == true }
                    if (next != null) { controls.next(model, next); break }
                }
                delay(250)
            }
        }
    }
    page.room?.let { room -> RoomSync(engine, room, player, controls) }
    val marker = session.markers.firstOrNull { controls.position in it.startMs until it.endMs }
    val mode = marker?.let { model.settings?.skipMode(it.kind) }
    LaunchedEffect(marker, mode, player, pip) {
        if (marker != null && mode == SkipMode.AUTO_SKIP && page.room == null) {
            var remaining = (model.settings?.autoSkipDelaySeconds?.toLong() ?: 0) * 1000
            while (player.currentPosition in marker.startMs until marker.endMs) {
                val playing = player.isPlaying
                if (playing && remaining <= 0) {
                    player.seekTo(marker.endMs)
                    break
                }
                delay(100)
                if (playing && player.isPlaying) remaining -= 100
            }
        }
    }
}

@Composable
internal fun BoxScope.PlaybackOverlay(model: LibraryModel, page: Page.Play, session: PlaybackSessionInfo,
    player: Player, controls: PlaybackControls, visible: Boolean) {
    val marker = session.markers.firstOrNull { controls.position in it.startMs until it.endMs }
    if (marker != null && page.room == null && model.settings?.skipMode(marker.kind) != SkipMode.DISABLED) {
        FilledTonalButton({ player.seekTo(marker.endMs) }, Modifier.align(Alignment.BottomEnd).padding(bottom = 94.dp)) {
            Text("Skip " + marker.kind.name.lowercase().replace('_', ' '))
        }
    }
    val next = controls.queue.firstOrNull() ?: session.nextItem
    if (visible && next != null && page.room == null) {
        FilledTonalButton({ controls.next(model, next) },
            Modifier.align(Alignment.BottomEnd).padding(bottom = 145.dp)) {
            Text(if (controls.queue.isEmpty()) "Next episode" else "Next")
        }
    }
    if (page.room != null && !controls.connected) Text("Room media changed or disconnected",
        Modifier.align(Alignment.TopCenter).padding(top = 80.dp))
}

// The core projects a position from the relay clock. Never echo corrections back as user commands.
@Composable
private fun RoomSync(engine: CinlumEngine, initial: WatchTogetherRoomState, player: Player, controls: PlaybackControls) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(player) {
        onDispose {
            engine.wtReportStatusForEpoch(initial.roomCode, initial.relayUrl, initial.selfPeerId,
                initial.mediaEpoch, "idle", "matched")
        }
    }
    LaunchedEffect(player, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            var applying = false
            var grace = 0L
            val listener = object : Player.Listener {
                fun send(action: () -> Unit) {
                    if (applying) return
                    val room = engine.wtState()
                    if (room != null && initial.sameMedia(room) && room.canControl) {
                        action()
                        grace = SystemClock.elapsedRealtime() + 700
                    }
                }
                override fun onPlayWhenReadyChanged(ready: Boolean, reason: Int) {
                    if (reason == Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
                        send { if (ready) engine.wtPlay() else engine.wtPause(player.currentPosition) }
                }
                override fun onPositionDiscontinuity(old: Player.PositionInfo, new: Player.PositionInfo, reason: Int) {
                    if (reason == Player.DISCONTINUITY_REASON_SEEK) send { engine.wtSeek(new.positionMs) }
                }
                override fun onPlaybackParametersChanged(parameters: androidx.media3.common.PlaybackParameters) {
                    send { engine.wtSetRate(parameters.speed.toDouble()) }
                }
            }
            player.addListener(listener)
            var last: String? = null
            try {
                while (isActive) {
                    val room = engine.wtState()
                    applying = true
                    if (room == null || !initial.sameMedia(room)) {
                        controls.connected = false
                        player.pause()
                        break
                    }
                    val status = if (player.playbackState == Player.STATE_READY) "ready" else "idle"
                    if (status != last) {
                        engine.wtReportStatusForEpoch(room.roomCode, room.relayUrl, room.selfPeerId, room.mediaEpoch, status, "matched")
                        last = status
                    }
                    if (SystemClock.elapsedRealtime() >= grace) {
                        val target = (room.positionMs + room.localOffsetMs).coerceAtLeast(0)
                        if (abs(player.currentPosition - target) > 1200) player.seekTo(target)
                        if (player.playWhenReady != room.isPlaying) player.playWhenReady = room.isPlaying
                        val speed = room.playbackRate.toFloat().coerceIn(0.25f, 3f)
                        if (player.playbackParameters.speed != speed) player.setPlaybackSpeed(speed)
                    }
                    applying = false
                    delay(350)
                }
            } finally { player.removeListener(listener) }
        }
    }
}
