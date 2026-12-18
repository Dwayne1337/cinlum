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

@Composable
fun ItemTools(model: LibraryModel, item: MediaItem, open: (Page) -> Unit) {
    val profile = model.library?.profile?.id ?: return
    val engine = model.engine
    Column {
        val run = rememberAction()
        LazyColumn(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            item { LinkCode(engine.buildItemDeepLink(item.serverId, item.id, profile)) }
            if (item.mediaType in listOf(MediaType.ARTIST, MediaType.ALBUM, MediaType.TRACK)) item {
                PrimaryAction("Instant Mix") { run {
                    val queue = nativeCall { engine.getInstantMix(item.serverId, item.id) }
                    open(Page.Play(queue.first(), queue = queue.drop(1)))
                } }
            }
            if (item.mediaType in listOf(MediaType.MOVIE, MediaType.EPISODE)) item {
                val room = remember { engine.wtState() }
                if (room != null && room.isConnected) {
                    if (room.isHost) PrimaryAction("Share with room") { run {
                        check(engine.wtSetMediaForEpoch(room.roomCode, room.relayUrl, room.selfPeerId,
                            room.mediaEpoch, item, null, item.viewOffsetMs))
                        val updated = withTimeoutOrNull(8000) {
                            var latest = engine.wtState()
                            while (latest == null || latest.mediaEpoch == room.mediaEpoch) {
                                delay(100)
                                latest = engine.wtState()
                            }
                            latest
                        }
                        check(updated != null && updated.roomCode == room.roomCode && updated.selfPeerId == room.selfPeerId &&
                            updated.cinlumItemId == item.id && updated.cinlumServerId == item.serverId)
                        open(Page.Play(item, room = updated))
                    } } else if (room.matchesCopy(item)) {
                        PrimaryAction("Use this copy for " + room.currentTitle) { open(Page.Play(item, room = room)) }
                    }
                }
            }
            if (item.mediaType == MediaType.SHOW) item {
                var count by remember { mutableStateOf("3") }
                var specials by remember { mutableStateOf(false) }
                Section("Save a sync rule")
                Caption("Saved rules do not start automatic downloads.")
                Field("Unwatched episodes", count) { count = it }
                FilterChip(specials, { specials = !specials }, { Text("Include specials") })
                PrimaryAction("Save rule", enabled = count.toIntOrNull() in 1..100) { run {
                    val rule = SyncRule(java.util.UUID.randomUUID().toString(), item.serverId, item.id,
                        item.title, count.toInt(), specials, profile, true)
                    nativeCall { engine.upsertSyncRule(rule) }
                    open(Page.Downloads)
                } }
            }
            if (item.mediaType.canPlay) item {
                Load({ engine.getMediaDetail(item.serverId, item.id) }) { detail ->
                    if (detail.versions.isNotEmpty()) Section("Versions")
                    detail.versions.forEach { version ->
                        Text(version.title)
                        Caption(listOfNotNull(version.container, version.videoResolution, version.videoCodec,
                            version.audioCodec, version.sizeBytes?.let { "${it / 1048576} MB" }).joinToString(" · "))
                        version.streams.forEach { Caption(it.displayTitle) }
                        Row {
                            TextButton({ open(Page.Play(item, version.id)) }) { Text("Play version") }
                            TextButton({ run {
                                nativeCall { engine.enqueueDownloadForProfile(profile, item, version.id) }
                                open(Page.Downloads)
                            } }) { Text("Download version") }
                        }
                    }
                }
            }
            if (item.serverType == ServerType.PLEX && item.mediaType in listOf(MediaType.MOVIE, MediaType.EPISODE)) {
                item { OnlineSubtitles(engine, item) }
            }
            if (item.mediaType == MediaType.MOVIE || item.mediaType == MediaType.EPISODE) item {
                var copies by remember { mutableStateOf<MediaCopySearch?>(null) }
                OutlinedButton({ run { copies = nativeCall { engine.lookupMediaCopies(item) } } }) {
                    Text("Find copies on other servers")
                }
                copies?.let { result ->
                    if (!result.complete) Caption("Some servers could not be searched.")
                    val others = result.matches.filter { it.serverId != item.serverId || it.id != item.id }
                    if (others.isEmpty()) Caption("No other copies found.")
                    others.forEach { media ->
                        Entry(media.title, media.serverName) { open(Page.Details(media, true)) }
                    }
                }
            }
            items(item.alternateCopies) { copy ->
                Entry(copy.serverName, listOfNotNull(copy.libraryTitle, copy.resolution).joinToString(" · ")) {
                    run {
                        val other = nativeCall { engine.getMediaDetail(copy.serverId, copy.itemId).item }
                        open(Page.Details(other, true))
                    }
                }
            }
            if (model.library?.servers?.any { it.id == item.serverId && it.isOwned } == true) {
                item { MetadataEditor(engine, item, open) }
            }
        }
    }
}

@Composable
private fun MetadataEditor(engine: CinlumEngine, item: MediaItem, open: (Page) -> Unit) {
    var genres by remember { mutableStateOf(item.genres.joinToString(", ")) }
    var title by remember { mutableStateOf(item.title) }
    var summary by remember { mutableStateOf(item.summary.orEmpty()) }
    var year by remember { mutableStateOf(item.year?.toString().orEmpty()) }
    var sort by remember { mutableStateOf(item.sortTitle.orEmpty()) }
    var tagline by remember { mutableStateOf(item.tagline.orEmpty()) }
    var rating by remember { mutableStateOf(item.contentRating.orEmpty()) }
    val run = rememberAction()
    Section("Edit metadata")
    Field("Title", title) { title = it }
    Field("Sort title", sort) { sort = it }
    Field("Tagline", tagline) { tagline = it }
    Field("Year", year) { year = it }
    Field("Genres, separated by commas", genres) { genres = it }
    Field("Content rating", rating) { rating = it }
    OutlinedTextField(summary, { summary = it }, Modifier.fillMaxWidth(), label = { Text("Summary") })
    val fields = MetadataEditFields(title.takeIf { it != item.title }, sort.takeIf { it != item.sortTitle.orEmpty() },
        summary.takeIf { it != item.summary.orEmpty() }, tagline.takeIf { it != item.tagline.orEmpty() },
        year.toIntOrNull()?.takeIf { it != item.year }, rating.takeIf { it != item.contentRating.orEmpty() },
        genres.split(',').map { it.trim() }.filter { it.isNotEmpty() }.distinct().takeIf { it != item.genres })
    PrimaryAction("Save metadata", enabled = title.isNotBlank() && (year.isEmpty() || year.toIntOrNull() in 1..9999)) {
        run {
            nativeCall { engine.editMetadataFields(item.serverId, item.id, fields) }
            open(Page.Details(item, true))
        }
    }
}

@Composable
fun OnlineSubtitles(engine: CinlumEngine, item: MediaItem, refresh: (() -> Unit)? = null) {
    var language by remember { mutableStateOf("eng") }
    var query by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<List<SubtitleSearchResult>?>(null) }
    var saved by remember { mutableStateOf(false) }
    val run = rememberAction()
    Section("Online subtitles")
    Field("Language code", language) { language = it }
    Field("Search term (optional)", query) { query = it }
    OutlinedButton({ run {
        saved = false
        results = nativeCall { engine.searchOnlineSubtitles(item.serverId, item.id, language.trim(),
            query.trim().ifEmpty { null }) }
    } }, enabled = language.isNotBlank()) { Text("Search subtitles") }
    if (saved) {
        Caption("Subtitle downloaded.")
        if (refresh != null) OutlinedButton(refresh) { Text("Reload tracks at current position") }
    }
    if (results?.isEmpty() == true) Caption("No subtitles found.")
    results.orEmpty().forEach { row ->
        Entry(row.title, "${row.language} · ${row.codec} · Download") { run {
            nativeCall { engine.downloadOnlineSubtitle(item.serverId, item.id, row.downloadKey) }
            saved = true
        } }
    }
}
