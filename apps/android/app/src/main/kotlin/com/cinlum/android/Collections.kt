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

import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

internal data class Shortcut(val id: String, val page: Page, val caption: String)
internal val shortcuts = listOf(
    Shortcut("discover", Page.Discover, "Recommendations from your servers"),
    Shortcut("watchlist", Page.Watchlist, "Movies and shows saved on Plex"),
    Shortcut("explore", Page.Explore, "Discover titles and request media"),
    Shortcut("liveTV", Page.Live, "Channels and DVR schedule"),
    Shortcut("downloads", Page.Downloads, "Offline media and sync rules"),
    Shortcut("playlists", Page.Playlists, "Video and music"),
    Shortcut("watchTogether", Page.Party, "Create or join a room")
)

@Composable
fun More(settings: AppSettings?, open: (Page) -> Unit) {
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        items(shortcuts.filterNot { it.id in settings?.hiddenSidebarItems.orEmpty() }) { shortcut ->
            Entry(shortcut.page.title, shortcut.caption) { open(shortcut.page) }
        }
        item { Entry("Services", "Catalogs, remote and playback preferences") { open(Page.Services) } }
    }
}

@Composable
fun MediaList(rows: List<MediaItem>, open: (Page) -> Unit) {
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (rows.isEmpty()) item { Caption("Nothing here yet.") }
        items(rows) { Entry(it.title, it.serverName) { open(Page.Details(it)) } }
    }
}

// Actions stay local to the screen. Cancellation must not navigate after Back or a profile switch.
@Composable
fun rememberAction(): (suspend () -> Unit) -> Unit {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    error?.let { message ->
        AlertDialog(onDismissRequest = { error = null }, text = { Text(message) },
            confirmButton = { TextButton({ error = null }) { Text("OK") } })
    }
    return { block ->
        if (!busy) {
            busy = true
            scope.launch {
                try { block() }
                catch (e: Exception) { ensureActive(); error = e.userMessage() }
                finally { busy = false }
            }
        }
    }
}

internal fun LibraryState.playable(serverId: String, id: String, title: String, type: MediaType,
    duration: Long = 0): MediaItem {
    val server = servers.find { it.id == serverId }
    return MediaItem(null, id, serverId, server?.name ?: "Offline", server?.serverType ?: ServerType.PLEX,
        type, title, null, null, null, null, null, null, null, null, duration, 0, false, false,
        null, null, null, null, null, null, null, null, null, null, null, null, null, emptyList(),
        MediaBadges(null, false, false, null, null, false), ExternalIds(null, null, null, null), null, emptyList())
}

internal fun CinlumEngine.offlineSession(row: DownloadItem): PlaybackSessionInfo {
    val profile = activeProfile().id
    val current = listDownloads().single { it.id == row.id && it.profileId == profile &&
        it.itemId == row.itemId && it.serverId == row.serverId && it.versionId == row.versionId &&
        it.status == DownloadStatus.COMPLETED }
    val file = File(requireNotNull(current.localPath))
    require(file.isFile && file.canRead())
    val owner = current.progressOwner?.takeIf { it.profileId == profile && it.serverId == row.serverId }
    return PlaybackSessionInfo(file.toURI().toASCIIString(), null, null, true, true, emptyList(),
        current.versionId.orEmpty(), emptyList(), emptyList(), emptyList(), emptyList(),
        owner?.let { downloadResumePosition(it, current.itemId) } ?: 0, null, null, owner)
}

@Composable
fun Downloads(model: LibraryModel, open: (Page) -> Unit) {
    val engine = model.engine
    val state = model.library ?: return
    var rows by remember { mutableStateOf<List<DownloadItem>?>(null) }
    var rules by remember { mutableStateOf(emptyList<SyncRule>()) }
    var remove by remember { mutableStateOf<DownloadItem?>(null) }
    var restart by remember { mutableStateOf<DownloadItem?>(null) }
    var synced by remember { mutableStateOf<Int?>(null) }
    var error by remember { mutableStateOf(false) }
    LaunchedEffect(state.profile.id) {
        while (isActive) {
            try {
                val data = nativeCall { engine.listDownloads() to engine.listSyncRules() }
                rows = data.first.filter { it.profileId == state.profile.id }
                rules = data.second.filter { it.profileId == state.profile.id }
                error = false
            } catch (_: CinlumException) { error = true }
            delay(1000)
        }
    }
    Column {
        val run = rememberAction()
        if (error) Caption("Couldn’t refresh downloads.")
        if (rows == null && !error) CircularProgressIndicator()
        LazyColumn(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            item {
                TextButton({ run {
                    synced = nativeCall { engine.syncOfflineWatchStatesForProfile(state.profile.id) }
                } }) { Text("Sync watch history") }
                synced?.let { Caption("Synced $it watch updates") }
            }
            if (rows?.isEmpty() == true) item { Caption("No downloads yet. Download a movie, episode or track from its details.") }
            items(rows.orEmpty(), key = { it.id }) { row ->
                Column {
                    Text(row.title, style = MaterialTheme.typography.titleMedium)
                    Caption(listOfNotNull(row.subtitle, row.status.name.lowercase(), "${row.downloadedBytes / 1048576} MB").joinToString(" · "))
                    if (row.totalBytes > 0) LinearProgressIndicator(
                        progress = { (row.downloadedBytes.toFloat() / row.totalBytes).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth())
                    FlowRow {
                        when (row.status) {
                            DownloadStatus.COMPLETED -> TextButton({
                                open(Page.Play(state.playable(row.serverId, row.itemId, row.title, row.mediaType,
                                    row.durationMs), download = row))
                            }) { Text("Play offline") }
                            DownloadStatus.DOWNLOADING, DownloadStatus.QUEUED ->
                                TextButton({ run { nativeCall { engine.pauseDownloadChecked(row.id) } } }) { Text("Pause") }
                            else -> {
                                TextButton({ run { nativeCall { engine.resumeDownload(row.id) } } }) { Text("Resume") }
                                TextButton({ restart = row }) { Text("Restart") }
                            }
                        }
                        TextButton({ remove = row }) { Text("Delete") }
                    }
                }
            }
            if (rules.isNotEmpty()) item { Section("Saved rules") }
            items(rules) { rule ->
                Text(rule.title)
                Caption("Keep ${rule.keepUnwatchedCount} unwatched · Specials ${if (rule.includeSpecials) "included" else "excluded"}")
                TextButton({ run { nativeCall { engine.removeSyncRule(rule.id) } } }) { Text("Remove rule") }
            }
        }
        restart?.let { row ->
            AlertDialog(onDismissRequest = { restart = null }, title = { Text("Restart download?") },
                text = { Text("Discard the partial download of ${row.title} and start again?") },
                dismissButton = { TextButton({ restart = null }) { Text("Cancel") } },
                confirmButton = { TextButton({ restart = null; run { nativeCall { engine.restartDownload(row.id) } } }) { Text("Restart") } })
        }
        remove?.let { row ->
            AlertDialog(onDismissRequest = { remove = null }, title = { Text("Delete download?") },
                text = { Text(row.title) }, dismissButton = { TextButton({ remove = null }) { Text("Cancel") } },
                confirmButton = { TextButton({ remove = null; run { nativeCall { engine.deleteDownload(row.id) } } }) { Text("Delete") } })
        }
    }
}

internal fun LibraryState.tune(channel: LiveTvChannel) = Page.Play(
    playable(channel.serverId, channel.id, channel.name, MediaType.CHANNEL), channel = channel)

private fun programTime(seconds: Long) = DateTimeFormatter.ofPattern("EEE HH:mm")
    .withZone(ZoneId.systemDefault()).format(Instant.ofEpochSecond(seconds))

@Composable
fun LiveTV(model: LibraryModel, open: (Page) -> Unit) {
    var favorites by remember { mutableStateOf(false) }
    var dvr by remember { mutableStateOf(false) }
    var refresh by remember { mutableIntStateOf(0) }
    Column {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilterChip(!dvr, { dvr = false }, { Text("Channels") })
            FilterChip(dvr, { dvr = true }, { Text("DVR") })
            if (!dvr) FilterChip(favorites, { favorites = !favorites }, { Text("Favorites") })
            TextButton({ refresh++ }) { Text("Refresh") }
        }
        key(refresh, dvr) {
            if (dvr) Load({ model.engine.getDvrSchedule() }) { schedule ->
                LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (schedule.failedServerIds.isNotEmpty()) item { Caption("Some schedules are unavailable.") }
                    if (schedule.recordings.isEmpty()) item { Caption("No scheduled recordings.") }
                    items(schedule.recordings) {
                        Text(it.title)
                        Caption(listOf(it.channelName, if (it.isSeriesRule) "Series" else programTime(it.startEpoch), it.status).joinToString(" · "))
                    }
                }
            } else Load({ model.engine.getLiveTvLineup() }) { lineup ->
                val channels = lineup.channels.filter { !favorites || it.isFavorite }
                LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (lineup.failedServerIds.isNotEmpty() || lineup.failedTuners.isNotEmpty() ||
                        lineup.failedDvrKeys.isNotEmpty() || lineup.failedLineupIds.isNotEmpty())
                        item { Caption("Some channels or guides are unavailable.") }
                    if (channels.isEmpty()) item { Caption(if (favorites) "No favorite channels." else "No channels available.") }
                    items(channels) { channel ->
                        val now = channel.currentProgram
                        Entry("${channel.number}  ${channel.name}", listOfNotNull(channel.serverName,
                            now?.title, now?.takeIf { it.endEpoch > 0 }?.let { programTime(it.endEpoch) }).joinToString(" · ")) {
                            model.library?.let { open(it.tune(channel)) }
                        }
                    }
                }
            }
        }
    }
}
