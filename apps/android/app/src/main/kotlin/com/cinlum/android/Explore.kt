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

import androidx.compose.foundation.clickable
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.style.TextOverflow
import coil3.compose.AsyncImage

@Composable
internal fun CatalogShelf(title: String, rows: List<CatalogItem>, open: (Page) -> Unit) {
    if (rows.isEmpty()) return
    Section(title)
    LazyRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        items(rows) { seed ->
            Column(Modifier.width(116.dp).clickable { open(Page.CatalogItemPage(seed)) }) {
                AsyncImage(seed.posterUrl, null, Modifier.fillMaxWidth().aspectRatio(2f / 3).clip(cardShape),
                    contentScale = ContentScale.Crop)
                Text(seed.title, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Caption(listOfNotNull(seed.year, seed.seerrStatus).joinToString(" · "))
            }
        }
    }
}

@Composable
fun Watchlist(model: LibraryModel, open: (Page) -> Unit) {
    if (model.library?.servers.orEmpty().none { it.serverType == ServerType.PLEX }) {
        Entry("Connect Plex", "Sign in to see your watchlist") { open(Page.Connect()) }
        return
    }
    var refresh by remember { mutableIntStateOf(0) }
    var filter by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf<MediaType?>(null) }
    key(refresh) {
        Load({ model.engine.getExploreResult() }) { result ->
            val titles = result.rows.firstOrNull { it.id == "plex-watchlist" }?.items.orEmpty()
            if ("plex-watchlist" in result.failedRowIds) {
                Failure("Plex watchlist unavailable.") { refresh++ }
                return@Load
            }
            val visible = titles.filter { filter == null || it.mediaType == filter }
            LazyColumn(verticalArrangement = Arrangement.spacedBy(12.dp),
                contentPadding = PaddingValues(bottom = LocalVideoInset.current)) {
                item {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Caption("${visible.size} of ${titles.size} saved · Plex")
                        Spacer(Modifier.weight(1f))
                        TextButton({ refresh++ }) { Text("Refresh") }
                    }
                    if (titles.isNotEmpty()) {
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            for ((label, type) in listOf("All" to null, "Movies" to MediaType.MOVIE, "Shows" to MediaType.SHOW)) {
                                FilterChip(selected = type == filter, onClick = { filter = type }, label = { Text(label) })
                            }
                        }
                    }
                }
                if (titles.isEmpty()) item { Caption("Save a movie or series to see it here.") }
                else if (visible.isEmpty()) item { Caption("No saved titles match this filter.") }
                items(visible) { title ->
                    Entry(title.title, listOfNotNull(title.year, title.seerrStatus).joinToString(" · ")) {
                        open(Page.CatalogItemPage(title))
                    }
                }
            }
        }
    }
}

@Composable
fun Explore(model: LibraryModel, open: (Page) -> Unit) {
    var query by remember { mutableStateOf("") }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (!model.settings?.seerrUrl.isNullOrBlank()) {
            Field("Search Seerr", query) { query = it }
        }
        key(query.trim()) {
            if (query.isBlank()) Load({ model.engine.getExploreResult() }) { result ->
                LazyColumn(verticalArrangement = Arrangement.spacedBy(14.dp),
                    contentPadding = PaddingValues(bottom = LocalVideoInset.current)) {
                    if (!result.configured) item { Caption("Connect Plex or configure a catalog in Services.") }
                    if (result.failedRowIds.isNotEmpty()) item { Caption("Some catalogs are unavailable.") }
                    if (result.configured && result.rows.all { it.items.isEmpty() }) item { Caption("No recommendations yet.") }
                    items(result.rows) { row -> CatalogShelf(row.title, row.items, open) }
                }
            } else Load({ delay(350); model.engine.searchCatalog(query.trim()) }) { rows ->
                LazyColumn {
                    if (rows.isEmpty()) item { Caption("No results found.") }
                    items(rows) { seed ->
                        Entry(seed.title, listOfNotNull(seed.year, seed.seerrStatus).joinToString(" · ")) {
                            open(Page.CatalogItemPage(seed))
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun PersonPage(model: LibraryModel, page: Page.Person, open: (Page) -> Unit) {
    Load({ model.engine.getPersonDetail(page.server, page.person) }) { detail ->
        LazyColumn(verticalArrangement = Arrangement.spacedBy(12.dp),
            contentPadding = PaddingValues(bottom = LocalVideoInset.current)) {
            item { Caption(listOfNotNull(detail.birthday, detail.birthplace).joinToString(" · ")) }
            detail.biography?.let { item { Text(it) } }
            if (detail.libraryIncomplete) item { Caption("Some libraries could not be searched.") }
            item { Shelf("Movies", detail.movies, open) }
            item { Shelf("Shows", detail.shows, open) }
            item { CatalogShelf("Known for", detail.knownFor, open) }
        }
    }
}

@Composable
fun CatalogPage(model: LibraryModel, seed: CatalogItem, open: (Page) -> Unit) {
    val settings = model.settings ?: return
    val profile = model.library?.profile?.id ?: return
    Load({ model.engine.getCatalogDetail(seed) }) { detail ->
        val item = detail.item
        var listed by remember { mutableStateOf(item.inWatchlist) }
        Column {
            val run = rememberAction()
            LazyColumn(verticalArrangement = Arrangement.spacedBy(12.dp),
                contentPadding = PaddingValues(bottom = LocalVideoInset.current)) {
                item {
                    (item.backdropUrl ?: item.posterUrl)?.let { DetailArtwork(it) }
                    Caption(listOfNotNull(item.year, item.rating, item.seerrStatus).joinToString(" · "))
                    Text(detail.genres.joinToString())
                    item.summary?.let { Synopsis(it) }
                    if (detail.metadataError != null) Caption("Some details could not be loaded.")
                }
                item { Shelf("In your libraries", detail.localItems, open) }
                if (item.source == CatalogSource.PLEX_DISCOVER) item {
                    OutlinedButton({ run {
                        val add = !listed
                        nativeCall { model.engine.toggleWatchlistForProfile(profile, item.id, add) }
                        listed = add
                    } }) { Text(if (listed) "Remove from watchlist" else "Add to watchlist") }
                }
                val id = item.externalIds.tmdb?.toLongOrNull()
                if (id != null && !settings.seerrUrl.isNullOrBlank() &&
                    item.mediaType in listOf(MediaType.MOVIE, MediaType.SHOW)) item {
                    RequestForm(detail, id) { payload ->
                        nativeCall { model.engine.requestOnSeerrIfCurrent(profile, payload, settings) }
                    }
                }
                item { CatalogShelf("Recommendations", detail.recommendations, open) }
                items(detail.cast) { person ->
                    Entry(person.name, person.role.orEmpty()) { open(Page.Person(person, null)) }
                }
            }
        }
    }
}

@Composable
private fun RequestForm(detail: CatalogDetail, id: Long, request: suspend (SeerrRequestPayload) -> Unit) {
    var uhd by remember { mutableStateOf(false) }
    var selected by remember { mutableStateOf(emptySet<Int>()) }
    var manual by remember { mutableStateOf("") }
    var advanced by remember { mutableStateOf(false) }
    var server by remember { mutableStateOf("") }
    var profile by remember { mutableStateOf("") }
    var folder by remember { mutableStateOf("") }
    var sent by remember { mutableStateOf(false) }
    val run = rememberAction()
    Section("Seerr")
    if (sent) { Caption("Request sent."); return }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(uhd, { uhd = !uhd }, { Text("4K") })
        detail.seasons.forEach { season ->
            FilterChip(season in selected, {
                selected = if (season in selected) selected - season else selected + season
            }, { Text(if (season == 0) "Specials" else "S$season") })
        }
    }
    val show = detail.item.mediaType == MediaType.SHOW
    if (show && detail.seasons.isEmpty()) {
        Field("Season numbers, separated by commas", manual) { manual = it }
    }
    val seasons = if (show && detail.seasons.isEmpty()) manual.split(',').map { it.trim().toIntOrNull() ?: -1 }
        else selected.sorted()
    val valid = !show || (seasons.isNotEmpty() && seasons.all { it >= 0 })
    if (!valid) Caption("Choose at least one season.")
    TextButton({ advanced = !advanced }) { Text("Advanced destination") }
    if (advanced) {
        Field("Server ID", server) { server = it }
        Field("Quality profile ID", profile) { profile = it }
        Field("Root folder", folder) { folder = it }
    }
    PrimaryAction("Request on Seerr", enabled = valid && (!advanced ||
        listOf(server, profile).all { it.isBlank() || it.toIntOrNull() != null })) {
        run {
            request(SeerrRequestPayload(id, detail.item.mediaType, uhd, seasons.distinct(),
                server.toIntOrNull().takeIf { advanced }, profile.toIntOrNull().takeIf { advanced },
                folder.takeIf { advanced && it.isNotBlank() }))
            sent = true
        }
    }
}
