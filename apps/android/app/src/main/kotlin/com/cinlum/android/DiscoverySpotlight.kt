package com.cinlum.android

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.cinlum_core.*

// Pick from the server recommendation rows. Give each shelf a turn before
// filling the remaining places from the first shelf.
internal fun spotlightItems(hubs: List<Hub>): List<MediaItem> {
    val rows = hubs.map { hub ->
        hub.items.filter { it.mediaType == MediaType.MOVIE || it.mediaType == MediaType.SHOW || it.mediaType == MediaType.EPISODE }
    }
    return (rows.mapNotNull { it.firstOrNull() }.asSequence() + rows.asSequence().flatten())
        .distinctBy { it.serverId to it.id }.take(5).toList()
}

@Composable
internal fun DiscoverySpotlight(hubs: List<Hub>, open: (Page) -> Unit) {
    val picks = remember(hubs) { spotlightItems(hubs) }
    if (picks.isEmpty()) return
    val pager = rememberPagerState { picks.size }
    Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.extraLarge).background(Color.Black),
        horizontalAlignment = Alignment.CenterHorizontally) {
        HorizontalPager(pager, Modifier.fillMaxWidth().testTag("discover.featured"),
            key = { picks[it].let { item -> "${item.serverId}::${item.id}" } }) { index ->
            val item = picks[index]
            val details = { open(Page.Details(item, explicit = true)) }
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val wide = maxWidth >= 590.dp
                val images = listOfNotNull(item.squareArtUrl.takeUnless { wide }, item.artUrl, item.thumbUrl,
                    item.squareArtUrl).distinct()
                var attempt by remember(images) { mutableIntStateOf(0) }
                val url = images.getOrNull(attempt)
                @Composable fun Artwork(modifier: Modifier) {
                    if (url != null) key(url) {
                        Box(modifier.heightIn(max = if (wide) 360.dp else 400.dp)
                            .clickable(onClickLabel = "Details for ${item.title}", onClick = details)) {
                            DetailArtwork(url, square = url == item.squareArtUrl) { attempt++ }
                        }
                    }
                }
                if (wide && url != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Artwork(Modifier.weight(1.25f))
                        SpotlightInfo(item, Modifier.weight(1f), details, open)
                    }
                } else {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Artwork(Modifier.fillMaxWidth())
                        SpotlightInfo(item, Modifier.fillMaxWidth(), details, open)
                    }
                }
            }
        }
        if (picks.size > 1) Row(Modifier.padding(top = 4.dp, bottom = 10.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            repeat(picks.size) { i ->
                val selected = i == pager.currentPage
                Box(Modifier.size(if (selected) 18.dp else 6.dp, 6.dp)
                    .background(if (selected) Gold else Color.White.copy(alpha = 0.35f), CircleShape))
            }
        }
    }
}

@Composable
private fun SpotlightInfo(item: MediaItem, modifier: Modifier, details: () -> Unit, open: (Page) -> Unit) {
    Column(modifier.padding(horizontal = 10.dp, vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        DetailTitle(item, centered = true)
        val type = when (item.mediaType) {
            MediaType.SHOW -> "TV Show"
            MediaType.EPISODE -> listOfNotNull(item.grandparentTitle, item.parentIndexNumber?.let { "S$it" },
                item.indexNumber?.let { "E$it" }).joinToString(" ")
            else -> "Movie"
        }
        val facts = listOfNotNull(type, item.contentRating, item.year?.toString()).filter { it.isNotBlank() }
        if (facts.isNotEmpty()) Text(facts.joinToString("  ·  "), color = Color.White.copy(alpha = 0.8f),
            style = MaterialTheme.typography.labelMedium, textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally)) {
            val label = when {
                item.viewOffsetMs <= 0 -> "Play"
                item.durationMs > item.viewOffsetMs -> "${(item.durationMs - item.viewOffsetMs + 59999) / 60000} min left"
                else -> "Resume"
            }
            Button({ open(Page.Play(item)) }, shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = Gold, contentColor = Color.Black)) {
                Icon(Icons.Outlined.PlayArrow, null)
                Spacer(Modifier.width(4.dp))
                Text(label)
            }
            FilledTonalButton(details, Modifier.testTag("discover.details"), shape = CircleShape,
                colors = ButtonDefaults.filledTonalButtonColors(containerColor = Color.White.copy(alpha = 0.14f),
                    contentColor = Color.White)) { Text("Details") }
        }
        item.summary?.takeIf { it.isNotBlank() }?.let {
            Text(it, color = Color.White.copy(alpha = 0.72f), style = MaterialTheme.typography.bodyMedium,
                textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}
