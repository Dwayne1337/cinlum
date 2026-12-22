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

import android.content.Intent
import androidx.compose.foundation.clickable
import androidx.compose.ui.text.style.TextOverflow
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import coil3.compose.AsyncImage

// Keep the queue and HTTP credentials in process. No media URLs or tokens travel in intents.
internal class MusicQueue(private val app: CinlumApplication) {
    var current by mutableStateOf<Page.Play?>(null)
        private set
    var upcoming by mutableStateOf(emptyList<MediaItem>())
    var lyrics by mutableStateOf(emptyList<LyricsLine>())
    var position by mutableLongStateOf(0)
    var duration by mutableLongStateOf(0)
    var playing by mutableStateOf(false)
    var failed by mutableStateOf(false)
    var deadline by mutableLongStateOf(0)
    var stopAtEnd by mutableStateOf(false)
    var activeProfile: String? = null
    var service: MusicService? = null

    fun start(page: Page.Play, profile: String) {
        deadline = 0
        stopAtEnd = false
        activeProfile = profile
        upcoming = page.queue.filter { it.mediaType == MediaType.TRACK }
        select(page)
    }

    private fun select(page: Page.Play) {
        current = page
        lyrics = emptyList()
        position = 0
        duration = page.media.durationMs
        failed = false
        val running = service
        if (running != null) running.load(page)
        else app.startService(Intent(app, MusicService::class.java))
    }

    fun next() {
        val next = upcoming.firstOrNull() ?: return
        upcoming = upcoming.drop(1)
        select(Page.Play(next))
    }

    fun toggle() {
        val page = current ?: return
        val player = service?.player
        if (player == null || failed) select(page)
        else if (player.playWhenReady && player.playbackState != Player.STATE_ENDED) player.pause()
        else {
            if (player.playbackState == Player.STATE_ENDED) player.seekTo(0)
            player.play()
        }
    }

    fun stop() {
        current = null
        upcoming = emptyList()
        lyrics = emptyList()
        activeProfile = null
        service?.shutdown()
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class MusicService : MediaSessionService() {
    private val app get() = application as CinlumApplication
    private val music get() = app.music
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var loading: Job? = null
    private var progress: PlaybackProgress? = null
    private lateinit var session: MediaSession
    internal lateinit var player: ExoPlayer
        private set

    override fun onCreate() {
        super.onCreate()
        player = ExoPlayer.Builder(this).setAudioAttributes(AudioAttributes.DEFAULT, true)
            .setHandleAudioBecomingNoisy(true).setWakeMode(C.WAKE_MODE_LOCAL).build()
        session = MediaSession.Builder(this, player).build()
        addSession(session)
        music.service = this
        player.addListener(object : Player.Listener {
            override fun onIsPlayingChanged(isPlaying: Boolean) { music.playing = isPlaying }
            override fun onPlayerError(error: androidx.media3.common.PlaybackException) { music.failed = true }
            override fun onPlaybackStateChanged(playbackState: Int) {
                if (playbackState == Player.STATE_ENDED && !music.stopAtEnd) {
                    val ended = music.current
                    scope.launch {
                        yield()
                        if (music.current === ended && player.playbackState == Player.STATE_ENDED) music.next()
                    }
                }
            }
        })
        scope.launch {
            var ticks = 0
            while (isActive) {
                delay(250)
                music.position = player.currentPosition.coerceAtLeast(0)
                if (player.duration > 0) music.duration = player.duration
                if (player.isPlaying && ++ticks % 40 == 0) progress?.tick()
                if (music.deadline > 0 && android.os.SystemClock.elapsedRealtime() >= music.deadline) {
                    music.deadline = 0
                    player.pause()
                }
                if (music.current != null) app.engine.drainRemoteCommands().forEach { command ->
                    when (command) {
                        "play" -> player.play()
                        "pause" -> player.pause()
                        "toggle" -> music.toggle()
                        "seek_forward" -> player.seekTo(player.currentPosition + 10000)
                        "seek_backward" -> player.seekTo((player.currentPosition - 10000).coerceAtLeast(0))
                    }
                }
            }
        }
        music.current?.let { load(it) } ?: stopSelf()
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? =
        session.takeIf { controllerInfo.isTrusted || controllerInfo.packageName == packageName }

    private fun clearTrack() {
        loading?.cancel()
        progress?.let { it.stop(); player.removeListener(it) }
        progress = null
        player.stop()
        player.clearMediaItems()
    }

    internal fun load(page: Page.Play) {
        clearTrack()
        val item = page.media
        val profile = music.activeProfile
        loading = scope.launch {
            try {
                val source = nativeCall {
                    val engine = app.engine
                    check(engine.activeProfile().id == profile)
                    val quality = engine.getSettings().audioQuality
                    app.progress.startSession(item.id) {
                        page.download?.let { engine.offlineSession(it) }
                            ?: engine.startPlaybackSession(item.serverId, item.id, page.version,
                                TranscodeQuality.ORIGINAL).musicQuality(item.serverType, quality)
                    }
                }
                if (music.current !== page || music.activeProfile != profile) return@launch
                val metadata = MediaMetadata.Builder().setTitle(item.title).setAlbumTitle(item.parentTitle)
                    .setArtist(item.grandparentTitle).build()
                val media = source.playerItem(source.streamUrl).buildUpon().setMediaMetadata(metadata).build()
                val http = OkHttpDataSource.Factory(source.playbackHttpClient())
                val factory = DefaultMediaSourceFactory(DefaultDataSource.Factory(this@MusicService, http))
                progress = PlaybackProgress(source.progressOwner, item.id, { player.currentPosition },
                    { player.duration.takeIf { it > 0 } ?: item.durationMs }, app.progress::submit).also(player::addListener)
                player.setMediaSource(factory.createMediaSource(media), source.resumePositionMs)
                player.prepare()
                player.play()
                if (!source.isOffline) {
                    try { music.lyrics = nativeCall { app.engine.getTrackLyrics(item.serverId, item.id) } }
                    catch (_: CinlumException) { /* lyrics are optional */ }
                }
            } catch (e: Exception) { ensureActive(); music.failed = true }
        }
    }

    internal fun shutdown() {
        clearTrack()
        music.service = null
        stopSelf()
    }

    override fun onDestroy() {
        if (music.service === this) music.service = null
        scope.cancel()
        clearTrack()
        session.release()
        player.release()
        super.onDestroy()
    }
}

@Composable
internal fun MiniPlayer(music: MusicQueue, expand: () -> Unit) {
    val item = music.current?.media ?: return
    Surface(color = MaterialTheme.colorScheme.surfaceContainer, shape = cardShape) {
        Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).clickable(onClick = expand)) {
                Text(item.title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Caption(if (music.failed) "Playback failed" else item.parentTitle ?: item.serverName)
            }
            TextButton(music::toggle) { Text(if (music.failed) "Retry" else if (music.playing) "Pause" else "Play") }
            if (music.upcoming.isNotEmpty()) TextButton(music::next) { Text("Next") }
            TextButton(music::stop) { Text("Stop") }
        }
    }
}

@Composable
internal fun NowPlaying(music: MusicQueue) {
    val current = music.current?.media ?: return
    var drag by remember(current) { mutableStateOf<Float?>(null) }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(bottom = 20.dp)) {
        item {
            AsyncImage(current.thumbUrl ?: current.artUrl, null, Modifier.fillMaxWidth().height(190.dp))
            Section(current.title)
            Caption(listOfNotNull(current.grandparentTitle, current.parentTitle).joinToString(" · "))
            val duration = music.duration.coerceAtLeast(1).toFloat()
            val slider = remember(duration) { SliderState(0f, trackRange = 0f..duration) }
            slider.value = drag ?: music.position.toFloat().coerceIn(0f, duration)
            Slider(state = slider, onValueChange = { drag = it }, onValueChangeFinished = {
                    drag?.let { music.service?.player?.seekTo(it.toLong()) }
                    drag = null
                })
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                listOf(0, 15, 30, 60, -1).forEach { minutes ->
                    FilterChip(if (minutes < 0) music.stopAtEnd else if (minutes == 0)
                        music.deadline == 0L && !music.stopAtEnd else false, {
                        music.stopAtEnd = minutes < 0
                        music.deadline = if (minutes > 0) android.os.SystemClock.elapsedRealtime() + minutes * 60000L else 0
                    }, { Text(when (minutes) { -1 -> "End of track"; 0 -> "Timer off"; else -> "$minutes min" }) })
                }
            }
            if (music.deadline > 0) Caption("Sleep timer active")
        }
        if (music.upcoming.isNotEmpty()) {
            item { TextButton({ music.upcoming = music.upcoming.shuffled() }) { Text("Shuffle queue") } }
            items(music.upcoming.size) { i ->
                val row = music.upcoming[i]
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(row.title, Modifier.weight(1f))
                    TextButton({ music.upcoming = listOf(row) + music.upcoming.filterIndexed { k, _ -> k != i } }) { Text("Play next") }
                    TextButton({ music.upcoming = music.upcoming.filterIndexed { k, _ -> k != i } }) { Text("Remove") }
                }
            }
        }
        if (music.lyrics.isNotEmpty()) item { Section("Lyrics") }
        val active = music.lyrics.indexOfLast { (it.timestampMs ?: Long.MAX_VALUE) <= music.position }
        items(music.lyrics.size) { index ->
            val line = music.lyrics[index]
            Text(line.text, Modifier.fillMaxWidth().clickable(enabled = line.timestampMs != null) {
                line.timestampMs?.let { music.service?.player?.seekTo(it) }
            }.padding(vertical = 6.dp), color = if (index == active) MaterialTheme.colorScheme.primary
                else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}
