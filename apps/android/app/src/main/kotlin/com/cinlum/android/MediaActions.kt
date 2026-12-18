package com.cinlum.android

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import uniffi.cinlum_core.*

internal class CardActions(val model: LibraryModel, val show: (MediaItem) -> Unit)

internal val LocalMediaActions = staticCompositionLocalOf<CardActions> {
    error("Media actions require a browse screen")
}

internal val MediaType.canPlay get() = this == MediaType.MOVIE || this == MediaType.EPISODE ||
    this == MediaType.CLIP || this == MediaType.TRACK
internal val MediaType.canMarkWatched get() = this == MediaType.SHOW || this == MediaType.SEASON ||
    (canPlay && this != MediaType.TRACK)

internal fun watchlistKey(type: MediaType, guid: String?): String? {
    val prefix = when (type) {
        MediaType.MOVIE -> "plex://movie/"
        MediaType.SHOW -> "plex://show/"
        else -> return null
    }
    return guid?.takeIf { it.startsWith(prefix) }?.removePrefix(prefix)
        ?.takeIf { it.isNotBlank() && it.all { c -> c.isLetterOrDigit() || c == '-' || c == '_' } }
}

@Composable
private fun ActionRow(name: String, icon: ImageVector, action: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = action)
        .heightIn(min = 48.dp).padding(horizontal = 18.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Icon(icon, null, Modifier.size(19.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(name, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
internal fun MediaActions(item: MediaItem, model: LibraryModel, state: LibraryState,
                          open: (Page) -> Unit, close: () -> Unit) {
    val context = LocalContext.current
    val link = remember(item.serverId, item.id, state.profile.name) {
        model.engine.buildItemDeepLink(item.serverId, item.id, state.profile.name)
    }
    val key = watchlistKey(item.mediaType, item.externalIds.plexGuid)
    val favorite = model.favorite(item)
    Dialog(onDismissRequest = close) {
        Column(Modifier.widthIn(max = 420.dp).background(MaterialTheme.colorScheme.surface, cardShape)
            .verticalScroll(rememberScrollState()).padding(vertical = 8.dp)) {
            Row(Modifier.padding(start = 18.dp, end = 6.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(item.title, style = MaterialTheme.typography.titleLarge,
                        maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Caption(item.serverName)
                }
                IconButton(close) { Icon(Icons.Outlined.Clear, "Close") }
            }
            HorizontalDivider()
            if (item.mediaType.canPlay) {
                ActionRow(if (item.viewOffsetMs > 0) "Resume" else "Play", Icons.Outlined.PlayArrow) {
                    close()
                    open(Page.Play(item))
                }
            }
            if (item.mediaType == MediaType.TRACK && model.music.current != null) {
                ActionRow("Play next", Icons.Outlined.Add) {
                    model.music.upcoming = listOf(item) + model.music.upcoming
                    close()
                }
                ActionRow("Add to queue", Icons.Outlined.Add) {
                    model.music.upcoming = model.music.upcoming + item
                    close()
                }
            }
            ActionRow("Show details", Icons.Outlined.Info) {
                close()
                open(Page.Details(item, explicit = true))
            }
            HorizontalDivider()
            if (item.mediaType.canMarkWatched) {
                ActionRow("Mark as Watched", Icons.Outlined.CheckCircle) {
                    close()
                    model.markWatched(item, true)
                }
                ActionRow("Mark as Unwatched", Icons.Outlined.Refresh) {
                    close()
                    model.markWatched(item, false)
                }
            }
            if (item.serverType != ServerType.PLEX) {
                ActionRow(if (favorite) "Remove from Favorites" else "Add to Favorites", Icons.Outlined.Favorite) {
                    close()
                    model.setFavorite(item, !favorite)
                }
            }
            if (key != null && state.servers.any { it.serverType == ServerType.PLEX }) {
                ActionRow("Add to Watchlist", Icons.Outlined.Add) {
                    close()
                    model.addToWatchlist(item, key)
                }
            }
            HorizontalDivider()
            ActionRow("Share", Icons.Outlined.Share) {
                close()
                val intent = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
                context.startActivity(Intent.createChooser(intent, item.title))
            }
            ActionRow("Copy cinlum:// Link", CopyIcon) {
                context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText(item.title, link))
                close()
            }
        }
    }
}
