package com.cinlum.android

import android.app.PictureInPictureParams
import android.content.pm.PackageManager
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.core.app.PictureInPictureModeChangedInfo
import androidx.core.util.Consumer
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.net.toUri
import androidx.core.graphics.toColorInt
import androidx.media3.ui.CaptionStyleCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.MediaItem as PlayerItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.common.C
import androidx.media3.common.AudioAttributes
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.TrackSelectionOverride
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.foundation.background
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.media3.datasource.okhttp.OkHttpDataSource
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.LoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.ui.PlayerView
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.cinlum_core.*

internal fun MediaStream.externalSubtitleMimeType(): String? {
    if (kind != StreamKind.SUBTITLE || externalUrl.isNullOrBlank()) return null
    return when (codec.trim().lowercase()) {
        "srt", "subrip" -> MimeTypes.APPLICATION_SUBRIP
        "vtt", "webvtt" -> MimeTypes.TEXT_VTT
        "ssa", "ass" -> MimeTypes.TEXT_SSA
        "ttml", "dfxp" -> MimeTypes.APPLICATION_TTML
        else -> null
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal fun PlaybackSessionInfo.playerItem(url: String): PlayerItem {
    val subtitles = subtitleStreams.mapNotNull { stream ->
        val mime = stream.externalSubtitleMimeType() ?: return@mapNotNull null
        val uri = stream.externalUrl?.toUri() ?: return@mapNotNull null
        val language = stream.languageCode?.takeIf { it.isNotBlank() } ?: stream.language
        PlayerItem.SubtitleConfiguration.Builder(uri)
            .setMimeType(mime)
            .setLanguage(language)
            .setLabel(stream.displayTitle)
            .setSelectionFlags(
                (if (stream.isDefault || stream.isSelected) C.SELECTION_FLAG_DEFAULT else 0) or
                    (if (stream.isForced) C.SELECTION_FLAG_FORCED else 0)
            )
            .build()
    }
    val source = PlayerItem.Builder().setUri(url).setSubtitleConfigurations(subtitles)
    if (url != streamUrl || url == hlsStreamUrl) source.setMimeType(MimeTypes.APPLICATION_M3U8)
    return source.build()
}

// A late session response may attach this observer after ON_STOP. Lifecycle only
// delivers onStart once the owner is started, including when already visible.
internal fun playbackSources(
    session: PlaybackSessionInfo,
    serverType: ServerType,
    prepare: (String, Long, okhttp3.OkHttpClient) -> Unit,
    play: () -> Unit,
    pause: () -> Unit
): PlaybackSources {
    val alternate = session.hlsStreamUrl?.takeIf { it != session.streamUrl }
    val fallback = alternate?.let { url ->
        // Plex can otherwise remux the same unsupported track into HLS.
        if (serverType == ServerType.PLEX) {
            url.replace("&directStream=1&", "&directStream=0&")
                .replace("&directStreamAudio=1&", "&directStreamAudio=0&")
        } else url
    }
    return PlaybackSources(session.streamUrl, session.resumePositionMs, fallback, { url, position ->
        val plexFallback = serverType == ServerType.PLEX && url != session.streamUrl
        prepare(url, position, session.playbackHttpClient(plexFallback))
    }, play, pause)
}

internal class PlaybackSources(
    private val initial: String,
    private val resumePosition: Long,
    private var fallback: String?,
    private val prepare: (String, Long) -> Unit,
    private val play: () -> Unit,
    private val pause: () -> Unit
) : DefaultLifecycleObserver {
    private var pending = true

    override fun onStart(owner: LifecycleOwner) {
        if (!pending) return
        pending = false
        play()
        prepare(initial, resumePosition)
    }

    override fun onStop(owner: LifecycleOwner) = pause()

    fun recover(position: Long): Boolean {
        val alternate = fallback ?: return false
        fallback = null
        // Changing the source leaves the user's or lifecycle's pause intact.
        prepare(alternate, position)
        return true
    }
}

// Keep the full video player awake through pauses, buffering and seeks.
internal fun keepPlayerScreenOn(isMusic: Boolean, inPiP: Boolean) = !isMusic && !inPiP

internal class PlaybackProgress(
    private val owner: ProgressOwner?,
    private val itemId: String,
    private val position: () -> Long,
    private val duration: () -> Long,
    private val send: (ProgressUpdate) -> Unit
) : Player.Listener {
    // A failed prepare can still expose the initial resume offset.
    private var started = false

    override fun onIsPlayingChanged(isPlaying: Boolean) {
        if (!isPlaying || started || owner == null) return
        started = true
        // Duration may still be unknown at the first frame. Start is a
        // notification only, so it needn't wait for a valid checkpoint.
        send(ProgressUpdate(owner, itemId, position().coerceAtLeast(0), duration().coerceAtLeast(0), "started"))
    }

    override fun onPlaybackStateChanged(playbackState: Int) {
        if (playbackState == Player.STATE_ENDED) stop()
    }

    override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
        if (!playWhenReady) report("paused")
    }

    private fun report(status: String) {
        if (!started || owner == null) return
        val current = position()
        val length = duration()
        if (status == "stopped" || (current >= 0 && length > 0)) {
            send(ProgressUpdate(owner, itemId, current.coerceAtLeast(0), length.coerceAtLeast(0), status))
        }
    }

    fun tick() = report("playing")

    fun stop() {
        // End and disposal can both ask for a final report. Replay re-arms it.
        report("stopped")
        started = false
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
fun Playback(model: LibraryModel, page: Page.Play, mini: Boolean, inPiP: Boolean, back: () -> Unit, resize: () -> Unit) {
    val item = page.media
    var attempt by remember { mutableIntStateOf(0) }
    key(attempt) {
        if (item.mediaType == MediaType.SHOW || item.mediaType == MediaType.SEASON) {
            Load({
                val resolved = model.engine.preparePlayback(item.serverId, item.id, null,
                    model.settings?.transcodeQuality ?: TranscodeQuality.ORIGINAL)
                requireNotNull(resolved.detail).item.also { check(it.mediaType == MediaType.EPISODE) }
            }) { episode -> PlayerScreen(model, page, episode, mini, inPiP, resize, back, retry = { attempt++ }) }
        } else PlayerScreen(model, page, item, mini, inPiP, resize, back, retry = { attempt++ })
    }
}

// Compose writes the target on the UI thread. ExoPlayer reads it on its playback
// thread without replacing the player, allocator, tracks or progress session.
internal class BufferTarget(private val budget: Int) {
    @Volatile var seconds: Int? = null

    fun atLimit(allocated: Int) = seconds != null && allocated >= budget

    fun continueLoading(bufferedUs: Long, allocated: Int): Boolean? =
        seconds?.let { bufferedUs < it * 1_000_000L && allocated < budget }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
private class LiveLoadControl : DefaultLoadControl() {
    val target = BufferTarget(minOf(Runtime.getRuntime().maxMemory() / 5, 64L * 1024 * 1024).toInt())

    override fun shouldContinueLoading(parameters: LoadControl.Parameters): Boolean =
        target.continueLoading(parameters.bufferedDurationUs, getAllocator(parameters.playerId).totalBytesAllocated)
            ?: super.shouldContinueLoading(parameters)

    // A high bitrate can fill the manual byte budget before ExoPlayer's usual
    // startup threshold. Do not wait for bytes we have stopped requesting.
    override fun shouldStartPlayback(parameters: LoadControl.Parameters): Boolean =
        target.atLimit(getAllocator(parameters.playerId).totalBytesAllocated) || super.shouldStartPlayback(parameters)
}

internal fun canEnterPictureInPicture(playing: Boolean, videoSelected: Boolean, finishing: Boolean) =
    playing && videoSelected && !finishing

@Composable
private fun AutomaticPictureInPicture(activity: ComponentActivity?, player: Player, enabled: Boolean) {
    DisposableEffect(activity, player, enabled) {
        if (activity == null || !enabled ||
            !activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)) {
            return@DisposableEffect onDispose {}
        }
        fun eligible() = canEnterPictureInPicture(player.isPlaying,
            player.currentTracks.isTypeSelected(C.TRACK_TYPE_VIDEO), activity.isFinishing)
        fun autoEnter(enabled: Boolean) {
            activity.setPictureInPictureParams(PictureInPictureParams.Builder()
                .setAutoEnterEnabled(enabled).apply {
                        val rect = android.graphics.Rect()
                        if (activity.window.decorView.getGlobalVisibleRect(rect)) setSourceRectHint(rect)
                    }.build())
        }
        val listener = object : Player.Listener {
            override fun onEvents(player: Player, events: Player.Events) {
                if (events.containsAny(Player.EVENT_IS_PLAYING_CHANGED, Player.EVENT_TRACKS_CHANGED))
                    autoEnter(eligible())
            }
        }
        player.addListener(listener)
        autoEnter(eligible())
        onDispose {
            player.removeListener(listener)
            autoEnter(false)
        }
    }
}

@Composable
internal fun rememberPictureInPictureMode(): Boolean {
    val activity = LocalActivity.current as? ComponentActivity
    var inPiP by remember(activity) { mutableStateOf(activity?.isInPictureInPictureMode == true) }
    DisposableEffect(activity) {
        val listener = Consumer<PictureInPictureModeChangedInfo> { inPiP = it.isInPictureInPictureMode }
        activity?.addOnPictureInPictureModeChangedListener(listener)
        onDispose { activity?.removeOnPictureInPictureModeChangedListener(listener) }
    }
    return inPiP
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
private fun PlayerScreen(
    model: LibraryModel, page: Page.Play, item: MediaItem, mini: Boolean, inPiP: Boolean, resize: () -> Unit,
    back: () -> Unit, retry: () -> Unit
) {
    val activity = LocalActivity.current as? ComponentActivity
    var showBack by remember { mutableStateOf(true) }
    val defaults = model.settings?.playbackDefaults
    val isMusic = item.mediaType == MediaType.TRACK
    val quality = if (isMusic) TranscodeQuality.ORIGINAL else model.settings?.transcodeQuality ?: TranscodeQuality.ORIGINAL
    Box(Modifier.fillMaxSize().background(Color.Black), contentAlignment = Alignment.Center) {
        Load({
            model.progress.startSession(item.id) {
                val source = when {
                    page.download != null -> model.engine.offlineSession(page.download)
                    page.channel != null && item.serverType == ServerType.PLEX -> model.engine.tunePlexChannel(page.channel).session
                    else -> model.engine.startPlaybackSession(item.serverId, item.id, page.version, quality)
                }
                if (isMusic) source.musicQuality(item.serverType, model.settings?.audioQuality) else source
            }
        }) { session ->
            val context = LocalContext.current
            var failed by remember { mutableStateOf(false) }
            var zoomText by remember { mutableStateOf<String?>(null) }
            var hideZoom by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
            val zoomScope = rememberCoroutineScope()
            var zoom by remember(defaults?.zoom) { mutableFloatStateOf(defaults?.zoom?.toFloat() ?: 1f) }
            var fit by remember(defaults?.fit) { mutableStateOf(defaults?.fit ?: VideoFit.FIT) }
            var speed by remember { mutableDoubleStateOf(if (isMusic) 1.0 else defaults?.speed ?: 1.0) }
            var tracks by remember { mutableStateOf(Tracks.EMPTY) }
            var playing by remember { mutableStateOf(false) }
            val controls = remember { PlaybackControls(page) }
            var panel by remember { mutableStateOf(false) }
            val lifecycle = LocalLifecycleOwner.current.lifecycle
            val buffer = model.settings?.cacheAhead
            val seconds = remember(buffer) { buffer?.let(::cacheAheadSeconds) }
            val control = remember(session, lifecycle) { LiveLoadControl().apply { target.seconds = seconds } }
            SideEffect { control.target.seconds = seconds }
            val player = remember(session, lifecycle) {
                ExoPlayer.Builder(context, timedRenderers(context, defaults)).setSeekBackIncrementMs(10_000).setSeekForwardIncrementMs(10_000)
                    .setVideoChangeFrameRateStrategy(if (model.settings?.refreshRateMatching == true)
                        C.VIDEO_CHANGE_FRAME_RATE_STRATEGY_ONLY_IF_SEAMLESS else C.VIDEO_CHANGE_FRAME_RATE_STRATEGY_OFF)
                    .setLoadControl(control)
                    .setAudioAttributes(AudioAttributes.DEFAULT, true)
                    .setHandleAudioBecomingNoisy(true).build().apply {
                        val channels = when (model.settings?.audioChannelLimit) {
                            AudioChannelLimit.STEREO -> 2
                            AudioChannelLimit.SURROUND51 -> 6
                            else -> Int.MAX_VALUE
                        }
                        trackSelectionParameters = trackSelectionParameters.buildUpon().setMaxAudioChannelCount(channels).build()
                        val preset = model.settings?.shaderPreset
                        if (!isMusic && preset != null && preset != "none" && preset in videoPresets)
                            setVideoEffects(listOf(VideoUpscaler(preset)))
                    }
            }
            LaunchedEffect(player, controls.reloadTracks) {
                if (controls.reloadTracks == 0) return@LaunchedEffect
                try {
                    val refreshed = nativeCall {
                        model.engine.startPlaybackSession(item.serverId, item.id, session.versionId.ifBlank { null }, quality)
                    }
                    val current = player.currentMediaItem?.localConfiguration?.uri?.toString() ?: return@LaunchedEffect
                    val client = session.playbackHttpClient(item.serverType == ServerType.PLEX && current != session.streamUrl)
                    val factory = DefaultMediaSourceFactory(DefaultDataSource.Factory(context, OkHttpDataSource.Factory(client)))
                    val updated = session.copy(subtitleStreams = refreshed.subtitleStreams)
                    player.setMediaSource(factory.createMediaSource(updated.playerItem(current)), player.currentPosition)
                    player.prepare()
                } catch (_: CinlumException) {
                    model.saveError = "Couldn’t reload subtitle tracks."
                }
            }
            LaunchedEffect(player, tracks.isEmpty) {
                if (!tracks.isEmpty && model.settings?.rememberTracksPerTitle == true) {
                    try {
                        nativeCall { model.engine.getScopedTrackPref(controls.trackKey(session)) }
                            ?.let { player.restoreTracks(it, tracks) }
                    } catch (_: CinlumException) { /* use provider defaults */ }
                }
            }
            LaunchedEffect(defaults?.speed) {
                if (!isMusic) defaults?.let { player.setPlaybackSpeed(it.speed.toFloat().coerceIn(0.25f, 3f)) }
            }
            AutomaticPictureInPicture(activity, player, enabled = model.automaticPiP && !isMusic)
            val progress = remember(player) {
                PlaybackProgress(session.progressOwner.takeUnless { item.mediaType == MediaType.CHANNEL }, item.id,
                    position = { player.currentPosition },
                    duration = { player.duration.takeIf { it > 0 } ?: item.durationMs },
                    send = model.progress::submit)
            }
            DisposableEffect(player) {
                fun prepare(url: String, position: Long, client: okhttp3.OkHttpClient) {
                    val http = OkHttpDataSource.Factory(client)
                    val factory = DefaultMediaSourceFactory(DefaultDataSource.Factory(context, http))
                    player.setMediaSource(factory.createMediaSource(session.playerItem(url)), position)
                    player.prepare()
                }
                val sources = playbackSources(session, item.serverType,
                    ::prepare, player::play, player::pause)
                fun recover() {
                    if (!sources.recover(player.currentPosition)) {
                        failed = true
                        showBack = true
                        player.pause()
                    }
                }
                val listener = object : Player.Listener {
                    override fun onIsPlayingChanged(isPlaying: Boolean) { playing = isPlaying }
                    override fun onPlaybackParametersChanged(parameters: PlaybackParameters) {
                        speed = parameters.speed.toDouble()
                    }

                    override fun onTracksChanged(updated: Tracks) {
                        tracks = updated
                        // ExoPlayer can silently play only one half of an unsupported file.
                        if (updated.isEmpty) return
                        val unsupported = listOf(C.TRACK_TYPE_AUDIO, C.TRACK_TYPE_VIDEO).any {
                            updated.containsType(it) && !updated.isTypeSupported(it)
                        }
                        if (unsupported) recover()
                    }

                    override fun onPlayerError(error: PlaybackException) {
                        recover()
                    }
                }
                player.addListener(listener)
                player.addListener(progress)
                player.setPlaybackSpeed(speed.toFloat().coerceIn(0.25f, 3f))
                lifecycle.addObserver(sources)
                onDispose {
                    lifecycle.removeObserver(sources)
                    progress.stop()
                    player.removeListener(progress)
                    player.removeListener(listener)
                    player.release()
                }
            }
            LaunchedEffect(player) {
                while (true) {
                    delay(10000)
                    if (player.isPlaying) progress.tick()
                }
            }
            if (!failed) PlaybackEffects(model, page, session, player, controls, inPiP)
            if (failed) {
                Box(Modifier.padding(24.dp)) {
                    Failure("Playback failed. Check the server and media format.", retry)
                }
            } else {
                AndroidView(factory = {
                    VideoGestures(it).apply {
                        onZoom = { mode, value, label, released ->
                            fit = mode
                            zoom = value
                            zoomText = label
                            hideZoom?.cancel()
                            if (released) hideZoom = zoomScope.launch {
                                delay(800)
                                zoomText = null
                            }
                        }
                        video.apply {
                            this.player = player
                            subtitleView?.apply {
                                val hex = model.settings?.subtitleColorHex.orEmpty()
                                val foreground = if (hex.matches(Regex("#[0-9A-Fa-f]{6}"))) hex.toColorInt() else android.graphics.Color.WHITE
                                val alpha = ((model.settings?.subtitleBgOpacity ?: 0.45).coerceIn(0.0, 1.0) * 255).toInt()
                                setStyle(CaptionStyleCompat(foreground, alpha shl 24, 0,
                                    CaptionStyleCompat.EDGE_TYPE_DROP_SHADOW, android.graphics.Color.BLACK, null))
                                setFixedTextSize(android.util.TypedValue.COMPLEX_UNIT_SP,
                                    (model.settings?.subtitleFontSize ?: 24).coerceIn(18, 84) * 0.6f)
                                setBottomPaddingFraction(0.08f + (100 - (defaults?.subtitlePosition ?: 100).coerceIn(0, 100)) * 0.008f)
                            }
                            setShowSubtitleButton(false)
                            findViewById<View>(androidx.media3.ui.R.id.exo_settings)?.visibility = View.GONE
                            setShowNextButton(false)
                            setShowPreviousButton(false)
                            setControllerVisibilityListener(PlayerView.ControllerVisibilityListener { visibility ->
                                showBack = visibility == View.VISIBLE
                            })
                        }
                    }
                }, update = {
                    it.video.useController = !inPiP && !mini
                    it.video.keepScreenOn = keepPlayerScreenOn(isMusic, inPiP)
                    if (mini || inPiP) it.render(VideoFit.FIT, 1f) else it.render(fit, zoom)
                }, modifier = Modifier.fillMaxSize())
                if (mini && !inPiP) {
                    Row(Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(Color.Black.copy(alpha = 0.6f)),
                        horizontalArrangement = Arrangement.SpaceEvenly) {
                        IconButton(resize) { Icon(Icons.Default.KeyboardArrowUp, "Expand player", tint = Color.White) }
                        TextButton({ if (player.isPlaying) player.pause() else player.play() },
                            enabled = page.room == null) { Text(if (playing) "Pause" else "Play", color = Color.White) }
                        IconButton(back) { Icon(Icons.Default.Close, "Close player", tint = Color.White) }
                    }
                }
                if (!mini && !inPiP && (showBack || panel)) {
                    Row(Modifier.align(Alignment.TopEnd).fillMaxWidth().padding(start = 66.dp, top = 10.dp, end = 10.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(item.title, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, color = Color.White)
                        if (!isMusic) {
                            IconButton(resize) { Icon(Icons.Default.KeyboardArrowDown, "Minimize player", tint = Color.White) }
                            if (activity != null && activity.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE)) {
                                TextButton({
                                    val entered = runCatching { activity.enterPictureInPictureMode(PictureInPictureParams.Builder().build()) }
                                        .getOrDefault(false)
                                    if (!entered) resize()
                                }, enabled = canEnterPictureInPicture(playing, tracks.isTypeSelected(C.TRACK_TYPE_VIDEO), activity.isFinishing)) {
                                    Text("PiP", color = Color.White)
                                }
                            }
                            FilledTonalButton(shape = cardShape, onClick = {
                                fit = if (fit == VideoFit.FIT && zoom == 1f) VideoFit.FILL else VideoFit.FIT
                                zoom = 1f
                            }, contentPadding = PaddingValues(horizontal = 12.dp)) {
                                Text(when {
                                    zoom != 1f -> zoomLabel(zoom)
                                    fit == VideoFit.FIT -> "Fill"
                                    else -> "Fit"
                                })
                            }
                        }
                        FilledTonalButton(shape = cardShape, onClick = { panel = true },
                            modifier = Modifier.semantics { contentDescription = "Playback, tracks and chapters" },
                            contentPadding = PaddingValues(horizontal = 12.dp)) {
                            Text(speedLabel(speed) + "  ⋯")
                        }
                    }
                }
                if (!mini && !inPiP && !isMusic) zoomText?.let { label ->
                    Text(label, Modifier.align(Alignment.TopCenter).padding(top = 72.dp)
                        .background(Color(0xFF202020), cardShape).padding(horizontal = 16.dp, vertical = 8.dp),
                        color = Color.White, style = MaterialTheme.typography.labelLarge)
                }
                if (!mini && !inPiP) PlaybackOverlay(model, page, session, player, controls, showBack)
                if (panel && !mini && !inPiP) {
                    PlayerOptions(player, tracks, session, isMusic, fit, zoom, speed, { fit = it },
                        { zoom = it }, { panel = false }, model, controls)
                }
            }
        }
        if (showBack && !inPiP && !mini) {
            FilledTonalIconButton(back, Modifier.align(Alignment.TopStart).padding(10.dp), shape = cardShape) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back")
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
internal fun PlayerOptions(
    player: ExoPlayer, tracks: Tracks, session: PlaybackSessionInfo, music: Boolean,
    fit: VideoFit, zoom: Float, speed: Double, onFit: (VideoFit) -> Unit, onZoom: (Float) -> Unit,
    dismiss: () -> Unit, model: LibraryModel? = null, controls: PlaybackControls? = null
) {
    ModalBottomSheet(onDismissRequest = dismiss, containerColor = MaterialTheme.colorScheme.surface,
        shape = cardShape, dragHandle = null) {
        LazyColumn(Modifier.fillMaxWidth().padding(horizontal = 20.dp),
            contentPadding = PaddingValues(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            item { Section("Playback") }
            if (model != null) item { BufferChoice(model) }
            if (controls != null && model != null) item {
                controls.Options(model, player, dismiss)
            }
            if (!music) {
                item {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        VideoFit.entries.forEach { mode ->
                            FilterChip(fit == mode, { onFit(mode) }, { Text(mode.label) })
                        }
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("Zoom  " + zoomLabel(zoom), Modifier.weight(1f))
                        TextButton(onClick = { onZoom(1f); onFit(VideoFit.FIT) }) { Text("Reset") }
                    }
                    ZoomSlider(zoom, onZoom)
                }
            }
            item {
                Text("Speed", style = MaterialTheme.typography.titleMedium)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    speeds.forEach { rate ->
                        FilterChip(speed == rate, { player.setPlaybackSpeed(rate.toFloat()) }, { Text(speedLabel(rate)) })
                    }
                }
            }
            for (type in listOf(C.TRACK_TYPE_AUDIO, C.TRACK_TYPE_TEXT)) {
                val groups = tracks.groups.filter { it.type == type }
                if (groups.isEmpty()) continue
                item { Section(if (type == C.TRACK_TYPE_AUDIO) "Audio" else "Subtitles") }
                if (type == C.TRACK_TYPE_TEXT) item {
                    TrackChoice("Off", groups.none { it.isSelected }) {
                        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                            .clearOverridesOfType(type).setTrackTypeDisabled(type, true).build()
                        if (controls != null) model?.saveTrack(controls.trackKey(session), type, "off")
                    }
                }
                var number = 0
                for (group in groups) for (index in 0 until group.length) {
                    val format = group.getTrackFormat(index)
                    val forced = type == C.TRACK_TYPE_TEXT && format.selectionFlags and C.SELECTION_FLAG_FORCED != 0
                    val label = listOfNotNull(format.label, format.language,
                        "Forced".takeIf { forced && format.label?.contains("forced", ignoreCase = true) != true },
                        format.sampleMimeType?.substringAfter('/'))
                        .distinct().joinToString(" · ")
                    val title = "${++number}. $label"
                    item {
                        TrackChoice(title, group.isTrackSelected(index), group.isTrackSupported(index)) {
                            player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                                .setTrackTypeDisabled(type, false)
                                .setOverrideForType(TrackSelectionOverride(group.mediaTrackGroup, index)).build()
                            if (controls != null) model?.saveTrack(controls.trackKey(session), type, trackId(format))
                        }
                    }
                }
            }
            if (session.chapters.isNotEmpty()) {
                item { Section("Chapters") }
                items(session.chapters) { chapter ->
                    TextButton(onClick = { player.seekTo(chapter.startMs); dismiss() }) {
                        Text(chapter.title, Modifier.fillMaxWidth())
                    }
                }
            }
        }
    }
}

@Composable
private fun TrackChoice(title: String, selected: Boolean, enabled: Boolean = true, choose: () -> Unit) {
    Surface(choose, enabled = enabled, shape = cardShape) {
        Row(Modifier.fillMaxWidth().padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            RadioButton(selected, onClick = null, enabled = enabled)
            Spacer(Modifier.width(10.dp))
            Text(title)
        }
    }
}
