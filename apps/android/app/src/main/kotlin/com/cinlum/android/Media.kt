package com.cinlum.android

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PlayArrow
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
import androidx.compose.ui.unit.dp
import coil.compose.AsyncImage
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

private fun Modifier.mediaSelection(media: MediaItem, open: (Page) -> Unit) = combinedClickable(
    onClick = { open(Page.Details(media)) },
    onLongClickLabel = "Show details",
    onLongClick = { open(Page.Details(media, explicit = true)) }
)

@Composable
private fun Poster(media: MediaItem, open: (Page) -> Unit, modifier: Modifier = Modifier, landscape: Boolean = false) {
    Column(modifier.mediaSelection(media, open)) {
        val image = if (landscape) media.artUrl ?: media.thumbUrl else media.thumbUrl ?: media.artUrl
        Box(Modifier.fillMaxWidth().aspectRatio(if (landscape) 16f / 9 else 2f / 3)
            .clip(cardShape).background(MaterialTheme.colorScheme.surfaceContainer)) {
            AsyncImage(image, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            if (media.durationMs > 0 && media.viewOffsetMs > 0) {
                LinearProgressIndicator(
                    progress = { (media.viewOffsetMs.toFloat() / media.durationMs).coerceIn(0f, 1f) },
                    modifier = Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(8.dp).height(4.dp),
                    color = Gold, trackColor = Color.Black.copy(alpha = 0.6f), drawStopIndicator = {}
                )
            }
        }
        Spacer(Modifier.height(8.dp))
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
fun Spotlight(item: MediaItem, open: (Page) -> Unit) {
    Box(Modifier.fillMaxWidth().clip(cardShape).background(Color(0xFF17191E))
        .mediaSelection(item, open)) {
        AsyncImage(item.artUrl, null, Modifier.matchParentSize(), contentScale = ContentScale.Crop)
        Column(Modifier.fillMaxWidth().heightIn(min = 220.dp), verticalArrangement = Arrangement.Bottom) {
            Spacer(Modifier.height(46.dp).fillMaxWidth().background(Brush.verticalGradient(
                listOf(Color.Transparent, Color.Black.copy(alpha = 0.6f)))))
            Column(Modifier.fillMaxWidth().background(Brush.verticalGradient(
                listOf(Color.Black.copy(alpha = 0.6f), Color.Black.copy(alpha = 0.88f))))
                .padding(start = 18.dp, end = 18.dp, bottom = 18.dp)) {
                Text(item.title, style = MaterialTheme.typography.headlineMedium, maxLines = 2,
                    color = Color.White, overflow = TextOverflow.Ellipsis)
                Text(listOfNotNull(item.year?.toString(), item.contentRating, item.serverName).joinToString(" · "),
                    style = MaterialTheme.typography.bodyMedium, color = Color.White)
                Spacer(Modifier.height(10.dp))
                PrimaryAction(if (item.viewOffsetMs > 0) "Resume" else "Play", icon = Icons.Outlined.PlayArrow) {
                    open(Page.Play(item))
                }
            }
        }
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
        LazyRow(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            items(media) { Poster(it, open, Modifier.width(if (landscape) 268.dp else 154.dp), landscape) }
        }
    }
}

private const val PAGE_SIZE = 60

fun LibraryPage.hasMore(offset: Int): Boolean =
    items.isNotEmpty() && (totalCount?.let { offset + items.size < it } ?: true)

@Composable
fun Library(engine: CinlumEngine, page: Page.Library, open: (Page) -> Unit) {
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
        val query = LibraryQuery(section.serverId, section.id, "title", false, false, false,
            null, null, null, false, null, media.size, PAGE_SIZE)
        try {
            val response = nativeCall { engine.getLibraryPage(query) }
            ensureActive()
            page.more = response.hasMore(media.size)
            page.media = media + response.items
        } catch (e: Exception) {
            ensureActive()
            error = e.userMessage()
        }
    }
    LazyVerticalGrid(GridCells.Adaptive(108.dp), state = grid,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        item(span = { GridItemSpan(maxLineSpan) }) { Caption(section.serverName) }
        items(media) { Poster(it, open) }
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

@Composable
fun Search(engine: CinlumEngine, open: (Page) -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), shape = cardShape,
            placeholder = { Text("Search all servers") }, singleLine = true,
            leadingIcon = { Icon(Icons.Outlined.Search, null) },
            trailingIcon = {
                if (query.isNotEmpty()) IconButton({ query = "" }) { Icon(Icons.Outlined.Clear, "Clear search") }
            })
        val term = query.trim()
        if (term.isNotEmpty()) key(term) {
            Load({ delay(350); engine.searchAllServers(term) }) { result ->
                val sections = listOf("Movies" to result.movies, "Shows" to result.shows,
                    "Episodes" to result.episodes, "Music" to result.music).filter { it.second.isNotEmpty() }
                LazyColumn(verticalArrangement = Arrangement.spacedBy(20.dp)) {
                    searchMessage(sections.isNotEmpty(), result.failedServers)?.let { message ->
                        item { Caption(message) }
                    }
                    items(sections) { (title, items) -> Shelf(title, items, open) }
                }
            }
        }
    }
}

@Composable
fun Details(engine: CinlumEngine, media: MediaItem, open: (Page) -> Unit) {
    Load({ engine.getMediaDetail(media.serverId, media.id) }) { detail ->
        val item = detail.item
        LazyColumn(verticalArrangement = Arrangement.spacedBy(14.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
            item {
                AsyncImage(item.artUrl ?: item.thumbUrl, null, Modifier.fillMaxWidth().aspectRatio(16f / 9)
                    .clip(cardShape), contentScale = ContentScale.Crop)
            }
            item { Text(item.title, style = MaterialTheme.typography.headlineMedium) }
            item { Caption(listOfNotNull(item.year?.toString(), item.contentRating, item.serverName).joinToString(" · ")) }
            if (item.mediaType in listOf(MediaType.MOVIE, MediaType.EPISODE, MediaType.TRACK, MediaType.CLIP)) {
                item {
                    PrimaryAction(if (item.viewOffsetMs > 0) "Resume" else "Play", icon = Icons.Outlined.PlayArrow) {
                        open(Page.Play(item))
                    }
                }
            }
            item.summary?.let { item { Text(it, style = MaterialTheme.typography.bodyMedium) } }
            items(detail.children) { child ->
                Entry(child.title, child.subtitle.orEmpty()) { open(Page.Details(child)) }
            }
            item { Shelf("More like this", detail.related.filterNot { it.id == item.id && it.serverId == item.serverId }, open) }
        }
    }
}
