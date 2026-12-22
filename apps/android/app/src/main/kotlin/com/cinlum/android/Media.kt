package com.cinlum.android

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Clear
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import java.text.BreakIterator
import kotlinx.coroutines.*
import uniffi.cinlum_core.*

@Composable
fun <T : Any> Load(fetch: suspend () -> T, content: @Composable (T) -> Unit) {
    var value by remember { mutableStateOf<T?>(null) }
    var failure by remember { mutableStateOf<String?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    LaunchedEffect(attempt) {
        failure = null
        try {
            value = nativeCall(fetch)
        } catch (e: Exception) {
            ensureActive()
            failure = e.userMessage()
        }
    }
    when {
        failure != null -> Failure(failure!!) { attempt++ }
        value != null -> content(value!!)
        else -> CircularProgressIndicator()
    }
}

@Composable
private fun Poster(media: MediaItem, open: (Page) -> Unit, modifier: Modifier = Modifier, landscape: Boolean = false) {
    val actions = LocalMediaActions.current
    Column(modifier.combinedClickable(
        onClick = { open(Page.Details(media)) },
        onLongClickLabel = "More actions",
        onLongClick = { actions.show(media) }
    )) {
        val image = if (landscape) media.artUrl ?: media.thumbUrl else media.thumbUrl ?: media.artUrl
        Box(Modifier.fillMaxWidth().aspectRatio(when {
            landscape -> 16f / 9
            media.mediaType in listOf(MediaType.ALBUM, MediaType.ARTIST, MediaType.TRACK) -> 1f
            else -> 2f / 3
        })
            .clip(cardShape).background(MaterialTheme.colorScheme.surfaceContainer)) {
            AsyncImage(image, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            val remaining = (media.leafCount ?: 0) - (media.viewedLeafCount ?: 0)
            if (actions.model.watched(media)) {
                Icon(Icons.Outlined.CheckCircle, "Watched", Modifier.align(Alignment.TopEnd).padding(6.dp)
                    .background(Color.Black.copy(alpha = 0.8f), cardShape).padding(2.dp).size(18.dp), tint = Gold)
            } else if (media.mediaType == MediaType.SHOW && remaining > 0) {
                Text(remaining.toString(), Modifier.align(Alignment.TopEnd).padding(5.dp)
                    .background(Gold, CircleShape).padding(horizontal = 6.dp, vertical = 2.dp),
                    color = Color.Black, style = MaterialTheme.typography.labelSmall)
            } else if (media.durationMs > 0 && media.viewOffsetMs > 0) {
                LinearProgressIndicator(
                    progress = { (media.viewOffsetMs.toFloat() / media.durationMs).coerceIn(0f, 1f) },
                    modifier = Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(8.dp).height(4.dp),
                    color = Gold, trackColor = Color.Black.copy(alpha = 0.6f), drawStopIndicator = {}
                )
            }
        }
        Spacer(Modifier.height(5.dp))
        Text(media.title, style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        val info = if (media.mediaType == MediaType.EPISODE) {
            listOfNotNull(media.grandparentTitle, media.parentIndexNumber?.let { "S$it" },
                media.indexNumber?.let { "E$it" }).joinToString(" ")
        } else media.year?.toString() ?: media.subtitle
        Text(info.orEmpty(), style = MaterialTheme.typography.bodySmall, maxLines = 1,
            color = MaterialTheme.colorScheme.onSurfaceVariant, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun Shelf(title: String, media: List<MediaItem>, open: (Page) -> Unit, subtitle: String? = null) {
    if (media.isEmpty()) return
    val landscape = title == "Continue Watching" || media.all { it.mediaType == MediaType.EPISODE }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Column {
            Section(title)
            if (subtitle != null) Caption(subtitle)
        }
        LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            items(media) { Poster(it, open, Modifier.width(if (landscape) 208.dp else 124.dp), landscape) }
        }
    }
}

private const val PAGE_SIZE = 60

fun LibraryPage.hasMore(offset: Int): Boolean =
    items.isNotEmpty() && (totalCount?.let { offset + items.size < it } ?: true)

@Composable
fun Library(engine: CinlumEngine, page: Page.Library, open: (Page) -> Unit) {
    val query = page.query
    key(query) { LibraryGrid(engine, page, open) }
}

@Composable
private fun LibraryGrid(engine: CinlumEngine, page: Page.Library, open: (Page) -> Unit) {
    val section = page.section
    val media = page.media
    val more = page.more
    var error by remember { mutableStateOf<String?>(null) }
    var retry by remember { mutableIntStateOf(0) }
    val grid = rememberLazyGridState()
    val nearEnd by remember(media.size) {
        derivedStateOf { (grid.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= media.size - 8 }
    }
    LaunchedEffect(nearEnd, media.size, retry) {
        if (!nearEnd || !more || error != null) return@LaunchedEffect
        val query = page.query.copy(offset = page.nextOffset, limit = PAGE_SIZE)
        try {
            val response = withTimeoutOrNull(20_000L) { nativeCall { engine.getLibraryPage(query) } }
            ensureActive()
            if (response == null) {
                error = "The library took too long to respond. Try again."
                return@LaunchedEffect
            }
            page.totalCount = response.totalCount ?: page.totalCount
            // The server offset counts every row, including overlapping pages.
            val fresh = response.items.filter { page.loadedIds.add(it.serverId to it.id) }
            page.more = fresh.isNotEmpty() && response.hasMore(query.offset)
            page.nextOffset = query.offset + response.items.size
            page.media = media + fresh
        } catch (e: Exception) {
            ensureActive()
            error = e.userMessage()
        }
    }
    val minPoster = if (androidx.compose.ui.platform.LocalDensity.current.fontScale > 1.3f) 144.dp else 96.dp
    LazyVerticalGrid(GridCells.Adaptive(minPoster), state = grid,
        horizontalArrangement = Arrangement.spacedBy(9.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        contentPadding = PaddingValues(bottom = 24.dp + LocalVideoInset.current)) {
        item(span = { GridItemSpan(maxLineSpan) }) { LibraryFilters(engine, page, open) }
        items(media) { row ->
            Poster(row, { destination ->
                if (row.mediaType == MediaType.FOLDER) open(Page.Library(section, row)) else open(destination)
            })
        }
        item(span = { GridItemSpan(maxLineSpan) }) {
            when {
                error != null -> Failure(error!!) { error = null; retry++ }
                more -> LinearProgressIndicator()
                media.isEmpty() -> Caption("This library is empty.")
            }
        }
    }
}

internal fun searchMessage(hasResults: Boolean, failedServers: List<String>): String? = when {
    failedServers.isNotEmpty() -> "Couldn't search " + failedServers.joinToString()
    !hasResults -> "No results found."
    else -> null
}

internal fun librarySuggestions(items: Sequence<MediaItem>) =
    items.distinctBy { it.serverId to it.id }.take(24).toList()

@Composable
fun Search(model: LibraryModel, state: LibraryState, open: (Page) -> Unit) {
    val engine = model.engine
    var query by rememberSaveable { mutableStateOf("") }
    var catalog by remember { mutableStateOf<ExploreResult?>(null) }
    var failed by remember { mutableStateOf(false) }
    var refresh by remember { mutableIntStateOf(0) }
    val browsing = query.isBlank()
    LaunchedEffect(browsing, refresh) {
        if (!browsing || catalog != null) return@LaunchedEffect
        failed = false
        try {
            val result = nativeCall { engine.getExploreResult() }
            ensureActive()
            catalog = result
        } catch (_: Exception) {
            ensureActive()
            failed = true
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), shape = cardShape,
            placeholder = { Text("Search all servers") }, singleLine = true,
            leadingIcon = { Icon(Icons.Outlined.Search, null) },
            trailingIcon = {
                if (query.isNotEmpty()) IconButton({ query = "" }) { Icon(Icons.Outlined.Clear, "Clear search") }
            })
        val term = query.trim()
        if (term.isEmpty()) {
            val discovery = state.hubs.filterNot { it.homeShelf || it.items.isEmpty() }
            val fallback = if (discovery.isEmpty()) librarySuggestions(
                state.visibleCatalog(model.settings).hubs.asSequence().flatMap { it.items.asSequence() }
            ) else emptyList()
            val rows = catalog?.rows.orEmpty().filter { it.id != "plex-watchlist" && it.items.isNotEmpty() }
            val loading = model.refreshing || (catalog == null && !failed)
            LazyColumn(verticalArrangement = Arrangement.spacedBy(16.dp),
                contentPadding = PaddingValues(bottom = LocalVideoInset.current)) {
                item {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("Suggested for you", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                        TextButton({
                            catalog = null
                            refresh++
                            model.reload()
                        }, enabled = !loading) { Text("Refresh") }
                    }
                }
                items(discovery) { Shelf(it.title, it.items, open) }
                if (fallback.isNotEmpty()) item { Shelf("From your libraries", fallback, open) }
                items(rows) { CatalogShelf(it.title, it.items, open) }
                if (loading) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
                if (failed || catalog?.failedRowIds.orEmpty().any { it != "plex-watchlist" } || state.unavailable.isNotEmpty()) {
                    item { Caption("Some suggestions could not be loaded. Try Refresh.") }
                } else if (!loading && discovery.isEmpty() && fallback.isEmpty() && rows.isEmpty()) {
                    item { Caption(if (state.servers.isEmpty()) "Connect a server to search your libraries." else "No suggestions available.") }
                }
            }
        } else key(term) {
            Load({ delay(350); engine.searchAllServers(term) }) { result ->
                val sections = listOf("Movies" to result.movies, "Shows" to result.shows,
                    "Episodes" to result.episodes, "Music" to result.music).filter { it.second.isNotEmpty() }
                LazyColumn(verticalArrangement = Arrangement.spacedBy(20.dp),
                    contentPadding = PaddingValues(bottom = LocalVideoInset.current)) {
                    searchMessage(sections.isNotEmpty() || result.people.isNotEmpty(), result.failedServers)?.let { message ->
                        item { Caption(message) }
                    }
                    items(result.people) { person -> Entry(person.name, person.role ?: person.kind) { open(Page.Person(person, null)) } }
                    items(sections) { (title, items) -> Shelf(title, items, open) }
                }
            }
        }
    }
}

internal fun synopsisPreview(text: String): String? {
    val sentences = BreakIterator.getSentenceInstance()
    sentences.setText(text)
    val end = sentences.next(2)
    if (end == BreakIterator.DONE || text.substring(end).isBlank()) return null
    return text.substring(0, end).trim()
}

@Composable
internal fun Synopsis(text: String) {
    val preview = remember(text) { synopsisPreview(text) }
    var expanded by rememberSaveable(text) { mutableStateOf(false) }
    Column {
        Text(if (expanded) text else preview ?: text, style = MaterialTheme.typography.bodyMedium)
        if (preview != null) {
            TextButton({ expanded = !expanded }) { Text(if (expanded) "Read less" else "Read more") }
        }
    }
}

@Composable
private fun EpisodeLinks(item: MediaItem, preview: MediaItem?, open: (Page) -> Unit) {
    val source = preview?.takeIf { it.serverId == item.serverId && it.id == item.id }
    val seriesId = item.grandparentId ?: source?.grandparentId
    val seasonId = item.parentId ?: source?.parentId
    val series = item.grandparentTitle ?: source?.grandparentTitle ?: seriesId?.let { "Series" }
    val season = (item.parentIndexNumber ?: source?.parentIndexNumber)?.let { "S$it" }
        ?: item.parentTitle ?: source?.parentTitle ?: seasonId?.let { "Season" }
    val episode = (item.indexNumber ?: source?.indexNumber)?.let { "E$it" }
    val code = listOfNotNull(season, episode).joinToString(" – ")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        for ((label, id) in listOf(series to seriesId, code to seasonId)) {
            if (label.isNullOrBlank()) continue
            if (id.isNullOrBlank() || id == item.id) {
                Text(label, Modifier.padding(vertical = 12.dp), color = Color.White)
            } else {
                TextButton({ open(Page.Details(item.serverId, id, seasonId = seasonId.takeIf { id == seriesId })) },
                    colors = ButtonDefaults.textButtonColors(contentColor = Color.White)) { Text("$label ›") }
            }
        }
    }
}

@Composable
internal fun DetailArtwork(url: String, square: Boolean = false, onFailure: () -> Unit = {}) {
    var aspect by remember(url) { mutableFloatStateOf(if (square) 1f else 16f / 9f) }
    Box(Modifier.fillMaxWidth().background(Color.Black), contentAlignment = Alignment.TopCenter) {
        // The parent constrains the height in landscape. Let the width shrink
        // too so the fade follows the image, including a portrait fallback.
        Box(Modifier.aspectRatio(aspect).testTag("detail.artwork")) {
            AsyncImage(url, null, Modifier.matchParentSize(), contentScale = ContentScale.Fit,
                onSuccess = { state ->
                    val image = state.result.image
                    if (image.width > 0 && image.height > 0) aspect = image.width.toFloat() / image.height
                }, onError = { onFailure() })
            Box(Modifier.matchParentSize().background(Brush.verticalGradient(
                0f to Color.Black.copy(alpha = 0.38f), 0.2f to Color.Transparent,
                0.84f to Color.Transparent, 0.92f to Color.Black.copy(alpha = 0.14f),
                0.97f to Color.Black.copy(alpha = 0.60f), 1f to Color.Black
            )))
        }
    }
}

private fun runtime(ms: Long): String {
    val minutes = maxOf(1, ms / 60_000)
    return listOfNotNull((minutes / 60).takeIf { it > 0 }?.let { "${it}h" },
        (minutes % 60).takeIf { it > 0 }?.let { "${it}m" }).joinToString(" ")
}

@Composable
internal fun DetailTitle(item: MediaItem, centered: Boolean = false) {
    val logo = item.clearLogoUrl?.takeIf { item.mediaType == MediaType.SHOW || item.mediaType == MediaType.MOVIE }
    var ready by remember(logo) { mutableStateOf(false) }
    val alignment = if (centered) Alignment.Center else Alignment.CenterStart
    Box(contentAlignment = alignment) {
        if (logo != null) {
            AsyncImage(logo, if (ready) item.title else null,
                Modifier.widthIn(max = 260.dp).heightIn(max = 76.dp),
                contentScale = ContentScale.Fit, alignment = alignment,
                onSuccess = { ready = true }, onError = { ready = false })
        }
        if (!ready) Text(item.title, style = MaterialTheme.typography.headlineLarge, color = Color.White,
            textAlign = if (centered) androidx.compose.ui.text.style.TextAlign.Center else androidx.compose.ui.text.style.TextAlign.Start,
            maxLines = if (centered) 2 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun DetailBanner(item: MediaItem, preview: MediaItem?, inset: Dp, height: Dp, square: Boolean,
                         open: (Page) -> Unit, controls: @Composable () -> Unit) {
    val images = listOfNotNull(item.squareArtUrl.takeIf { square }, item.artUrl, item.thumbUrl).distinct()
    var index by remember(images) { mutableIntStateOf(0) }
    Column(Modifier.fillMaxWidth().background(Color.Black)) {
        Box(Modifier.fillMaxWidth().heightIn(max = (height - 56.dp).coerceAtLeast(96.dp))) {
            Spacer(Modifier.statusBarsPadding().height(64.dp))
            images.getOrNull(index)?.let { url ->
                key(url) { DetailArtwork(url, url == item.squareArtUrl) { index++ } }
            }
        }
        Column(Modifier.fillMaxWidth().padding(horizontal = inset).padding(top = 4.dp, bottom = 12.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (item.mediaType == MediaType.EPISODE) EpisodeLinks(item, preview, open)
            DetailTitle(item)
            val info = listOfNotNull(item.year?.toString(), item.contentRating, item.durationMs.takeIf { it > 0 }?.let(::runtime),
                item.badges.resolution?.let { if (it.toIntOrNull() != null) "${it}p" else it },
                when {
                    item.badges.isDolbyVision -> "Dolby Vision"
                    item.badges.isHdr -> "HDR"
                    else -> null
                })
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (value in info) {
                    Text(value, Modifier.background(Color.White.copy(alpha = 0.11f), CircleShape)
                        .padding(horizontal = 10.dp, vertical = 5.dp), color = Color.White, style = MaterialTheme.typography.labelMedium)
                }
                (item.audienceRating ?: item.rating)?.let {
                    Text("★ %.1f".format(it), Modifier.padding(5.dp), color = Gold, style = MaterialTheme.typography.labelLarge)
                }
            }
            Text((item.genres.take(3) + item.serverName).filter { it.isNotBlank() }.joinToString("  ·  "),
                style = MaterialTheme.typography.labelMedium, color = Color.White.copy(alpha = 0.72f))
            controls()
        }
    }
}

@Composable
private fun DetailActions(item: MediaItem, next: MediaItem?, open: (Page) -> Unit) {
    val actions = LocalMediaActions.current
    val target = next ?: item.takeIf { it.mediaType.canPlay }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (target != null) {
            val label = when {
                next?.parentIndexNumber != null && next.indexNumber != null -> "S${next.parentIndexNumber} E${next.indexNumber}"
                target.viewOffsetMs > 0 -> "Resume"
                else -> "Play"
            }
            Button({ open(Page.Play(target)) }, Modifier.heightIn(min = 48.dp), shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = Gold, contentColor = Color.Black)) {
                Icon(Icons.Outlined.PlayArrow, null)
                Spacer(Modifier.width(4.dp))
                Text(label)
            }
        }
        val colors = IconButtonDefaults.filledIconButtonColors(containerColor = Color.White.copy(alpha = 0.11f),
            contentColor = Color.White)
        if (item.mediaType.canMarkWatched) {
            val watched = actions.model.watched(item)
            FilledIconButton({ actions.model.markWatched(item, !watched) }, enabled = !actions.model.saving, colors = colors) {
                Icon(Icons.Outlined.CheckCircle, if (watched) "Mark as Unwatched" else "Mark as Watched",
                    tint = if (watched) Gold else Color.White)
            }
        }
        if (item.mediaType.canPlay && item.mediaType != MediaType.CLIP) {
            val run = rememberAction()
            FilledIconButton({ run {
                val model = actions.model
                val profile = model.library?.profile?.id ?: return@run
                nativeCall { model.engine.enqueueDownloadForProfile(profile, item, null) }
                open(Page.Downloads)
            } }, colors = colors) { Icon(painterResource(R.drawable.ic_download), "Download") }
        }
        FilledIconButton({ open(Page.Tools(item)) }, colors = colors) { Icon(Icons.Outlined.Settings, "Options") }
        FilledIconButton({ actions.show(item) }, colors = colors) { Icon(Icons.Outlined.MoreVert, "More actions") }
    }
}

@Composable
private fun EpisodeRow(child: MediaItem, open: (Page) -> Unit) {
    val actions = LocalMediaActions.current
    val title = child.indexNumber?.let { "E$it · ${child.title}" } ?: child.title
    Row(Modifier.fillMaxWidth().combinedClickable(onClick = { open(Page.Details(child)) },
        onLongClickLabel = "More actions", onLongClick = { actions.show(child) }),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.widthIn(max = 364.dp).fillMaxWidth(0.35f).aspectRatio(16f / 9)
            .clip(cardShape).background(MaterialTheme.colorScheme.surfaceContainer)) {
            AsyncImage(child.thumbUrl ?: child.artUrl, null, Modifier.matchParentSize(), contentScale = ContentScale.Crop)
            if (actions.model.watched(child)) {
                Icon(Icons.Outlined.CheckCircle, "Watched", Modifier.align(Alignment.TopEnd).padding(5.dp)
                    .size(18.dp).background(Color.Black.copy(alpha = 0.65f), CircleShape), tint = Gold)
            } else if (child.durationMs > 0 && child.viewOffsetMs > 0) {
                Box(Modifier.align(Alignment.BottomStart).fillMaxWidth(
                    (child.viewOffsetMs.toFloat() / child.durationMs).coerceIn(0f, 1f)).height(3.dp).background(Gold))
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(title, style = MaterialTheme.typography.titleSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (child.durationMs > 0) Text(runtime(child.durationMs), style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant)
            child.summary?.let { Text(it, style = MaterialTheme.typography.bodySmall, maxLines = 2,
                overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant) }
        }
    }
}

@Composable
fun Details(engine: CinlumEngine, page: Page.Details, inset: Dp, height: Dp, square: Boolean, open: (Page) -> Unit) {
    val actions = LocalMediaActions.current
    Load({ engine.getMediaDetail(page.serverId, page.itemId) }) { detail ->
        val item = detail.item
        val padding = Modifier.padding(horizontal = inset)
        val seasons = remember(detail) {
            if (item.mediaType == MediaType.SHOW) detail.children.filter { it.mediaType == MediaType.SEASON } else emptyList()
        }
        var selection by rememberSaveable(item.serverId, item.id) { mutableStateOf(page.seasonId) }
        val season = seasons.firstOrNull { it.id == selection }
            ?: seasons.firstOrNull { it.indexNumber != 0 && !actions.model.watched(it) }
            ?: seasons.firstOrNull { it.indexNumber != 0 } ?: seasons.firstOrNull()
        var attempt by remember(season?.id) { mutableIntStateOf(0) }
        var episodes by remember(season?.id, attempt) { mutableStateOf<List<MediaItem>?>(null) }
        var error by remember(season?.id, attempt) { mutableStateOf<String?>(null) }
        LaunchedEffect(season?.serverId, season?.id, attempt) {
            if (season != null) {
                try {
                    val result = nativeCall { engine.getMediaDetail(season.serverId, season.id) }
                    ensureActive()
                    episodes = result.children
                } catch (e: Exception) {
                    ensureActive()
                    error = e.userMessage()
                }
            }
        }
        val children = if (season != null) episodes.orEmpty() else detail.children
        val playable = children.filter { it.mediaType.canPlay }
        val next = if (item.mediaType == MediaType.SHOW || item.mediaType == MediaType.SEASON)
            playable.firstOrNull { !actions.model.watched(it) } ?: playable.firstOrNull() else null
        LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(14.dp),
            contentPadding = PaddingValues(bottom = 24.dp + LocalVideoInset.current)) {
            fun row(content: @Composable () -> Unit) {
                item { Box(padding) { content() } }
            }
            item {
                DetailBanner(item, page.preview, inset, height, square, open) { DetailActions(item, next, open) }
            }
            items(detail.trackerScores) { Box(padding) { Caption(it.source + " · " + it.value) } }
            item.summary?.takeIf { it.isNotBlank() }?.let {
                row { Column(verticalArrangement = Arrangement.spacedBy(8.dp)) { Section("Overview"); Synopsis(it) } }
            }
            if (season != null) {
                row {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Section("Episodes")
                        Spacer(Modifier.weight(1f))
                        TextButton({ open(Page.Details(season, explicit = true)) }) { Text("Season details ›") }
                    }
                }
                item {
                    val chips = androidx.compose.foundation.lazy.rememberLazyListState(
                        initialFirstVisibleItemIndex = seasons.indexOf(season).coerceAtLeast(0))
                    LazyRow(Modifier.testTag("detail.seasons"), state = chips, contentPadding = PaddingValues(horizontal = inset),
                        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(seasons) { option ->
                            FilterChip(selected = season.id == option.id, onClick = { selection = option.id },
                                label = { Text(option.title) }, shape = CircleShape,
                                colors = FilterChipDefaults.filterChipColors(selectedContainerColor = Gold,
                                    selectedLabelColor = Color.Black))
                        }
                    }
                }
                when {
                    error != null -> row { Failure(error.orEmpty()) { attempt++ } }
                    episodes == null -> row { CircularProgressIndicator() }
                    children.isEmpty() -> row { Caption("No episodes in this season.") }
                }
            } else if (item.mediaType == MediaType.SEASON && children.isNotEmpty()) row { Section("Episodes") }
            if (playable.isNotEmpty() && season == null) row {
                Row {
                    TextButton({ open(Page.Play(playable.first(), queue = playable.drop(1))) }) { Text("Play all") }
                    TextButton({
                        val queue = playable.shuffled()
                        open(Page.Play(queue.first(), queue = queue.drop(1)))
                    }) { Text("Shuffle") }
                }
            }
            items(children) { child ->
                Box(padding) {
                    if (child.mediaType == MediaType.EPISODE) EpisodeRow(child, open)
                    else Entry(child.title, child.subtitle.orEmpty()) { open(Page.Details(child)) }
                }
            }
            if (detail.extras.isNotEmpty()) row { Shelf("Extras", detail.extras, open) }
            if (detail.directors.isNotEmpty() || detail.cast.isNotEmpty()) row { Section("Cast & Crew") }
            items(detail.directors + detail.cast) { person ->
                Box(padding) { Entry(person.name, person.role ?: person.kind) { open(Page.Person(person, item.serverId)) } }
            }
            row { Shelf("More like this", detail.related.filterNot { it.id == item.id && it.serverId == item.serverId }, open) }
        }
    }
}

@Composable
private fun LibraryFilters(engine: CinlumEngine, page: Page.Library, open: (Page) -> Unit) {
    val q = page.query
    var expanded by rememberSaveable { mutableStateOf(false) }
    var genre by rememberSaveable { mutableStateOf(q.genre.orEmpty()) }
    var year by rememberSaveable { mutableStateOf(q.year?.toString().orEmpty()) }
    fun apply(query: LibraryQuery) {
        if (query == q) return
        page.media = emptyList()
        page.nextOffset = 0
        page.loadedIds.clear()
        page.totalCount = null
        page.more = true
        page.query = query
    }
    Column {
        val run = rememberAction()
        Caption(listOfNotNull(page.section.serverName, page.totalCount?.let { "$it titles" }).joinToString(" · "))
        val filters = listOfNotNull(q.genre, q.year, q.letter).size
        LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            item {
                FilterChip(q.unwatchedOnly, { apply(q.copy(unwatchedOnly = !q.unwatchedOnly)) },
                    { Text("Unwatched") }, shape = CircleShape)
            }
            item {
                FilterChip(expanded || filters > 0, { expanded = !expanded },
                    { Text(if (filters > 0) "Filters ($filters)" else "Filters") }, shape = CircleShape)
            }
            item {
                var sorting by remember { mutableStateOf(false) }
                Box {
                    AssistChip({ sorting = true }, { Text("Sort " + if (q.sortDescending) "↓" else "↑") }, shape = CircleShape)
                    DropdownMenu(sorting, { sorting = false }) {
                        for (sort in listOf("title", "year", "rating", "added", "duration")) {
                            val direction = if (sort != q.sortBy) "" else if (q.sortDescending) " ↓" else " ↑"
                            DropdownMenuItem(text = { Text(sort.replaceFirstChar { it.uppercase() } + direction) },
                                onClick = {
                                    sorting = false
                                    apply(q.copy(sortBy = sort, sortDescending = if (q.sortBy == sort) !q.sortDescending else sort != "title"))
                                })
                        }
                    }
                }
            }
            item { AssistChip({ open(Page.CollectionList(page.section)) }, { Text("Collections") }, shape = CircleShape) }
            if (page.section.serverType != ServerType.PLEX) item {
                FilterChip(q.favoritesOnly, { apply(q.copy(favoritesOnly = !q.favoritesOnly)) }, { Text("Favorites") })
            }
            if (page.folder == null) item {
                FilterChip(q.folderMode, { apply(q.copy(folderMode = !q.folderMode)) }, { Text("Folders") })
            }
            item {
                TextButton({ run {
                    val queue = nativeCall {
                        if (page.folder != null) engine.shuffleLibraryFolder(q.serverId, q.libraryId, page.folder.id)
                        else engine.shuffleLibrary(q.serverId, q.libraryId)
                    }
                    open(Page.Play(queue.first(), queue = queue.drop(1)))
                } }) { Text("Shuffle all") }
            }
        }
        if (expanded) {
            LazyRow {
                items(listOf("All") + ('A'..'Z').map { it.toString() }) { letter ->
                    val key = letter.takeUnless { it == "All" }
                    FilterChip(q.letter == key, { apply(q.copy(letter = key)) }, { Text(letter) }, Modifier.padding(end = 4.dp))
                }
            }
            Field("Genre", genre) { genre = it }
            Field("Year", year) { year = it }
            TextButton({ apply(q.copy(genre = genre.trim().ifEmpty { null }, year = year.toIntOrNull())) },
                enabled = year.isEmpty() || year.toIntOrNull() != null) { Text("Apply filters") }
        }
    }
}
