package com.cinlum.android

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import uniffi.cinlum_core.*

import androidx.compose.foundation.text.input.TextFieldState

private val DeepLinkAction.profileName: String? get() = when (this) {
    is DeepLinkAction.PlayItem -> profile
    is DeepLinkAction.PlayByExternalId -> profile
    is DeepLinkAction.TuneLiveChannel -> profile
    is DeepLinkAction.Open -> profile
}

internal fun DeepLinkAction.PlayByExternalId.matches(item: MediaItem): Boolean {
    if (item.mediaType != mediaType) return false
    val ids = item.externalIds
    val pairs = listOf(tmdb to ids.tmdb, tvdb to ids.tvdb, imdb to ids.imdb,
        plex?.substringAfterLast('/') to ids.plexGuid?.substringAfterLast('/'))
        .filter { it.first != null && it.second != null }
    return pairs.isNotEmpty() && pairs.all { it.first == it.second }
}

private suspend fun CinlumEngine.resolveTitle(link: DeepLinkAction.PlayByExternalId): MediaItem {
    require(link.mode == "next")
    val term = listOfNotNull(link.imdb, link.tmdb, link.tvdb, link.plex).first()
    val search = searchAllServers(term)
    (search.movies + search.shows).firstOrNull(link::matches)?.let { return it }
    val kind = if (link.mediaType == MediaType.MOVIE) LibraryKind.MOVIES else LibraryKind.SHOWS
    for (section in getLibraryDiscovery().sections.filter { it.kind == kind || it.kind == LibraryKind.MIXED }) {
        val query = LibraryQuery(section.serverId, section.id, "title", false, false, false,
            null, null, null, false, null, 0, 120)
        val rows = try { getCompleteLibrary(query).items } catch (_: CinlumException) { continue }
        rows.firstOrNull(link::matches)?.let { return it }
    }
    error("No matching title")
}

private suspend fun CinlumEngine.destination(action: DeepLinkAction, state: LibraryState): Page? {
    val item = when (action) {
        is DeepLinkAction.Open -> return null
        is DeepLinkAction.PlayItem -> {
            require(state.servers.any { it.id == action.serverId })
            getMediaDetail(action.serverId, action.itemId).item
        }
        is DeepLinkAction.PlayByExternalId -> resolveTitle(action)
        is DeepLinkAction.TuneLiveChannel -> {
            require(action.start == "live")
            val channel = getLiveTvLineup().channels.first {
                (action.serverId == null || action.serverId == it.serverId) &&
                    (it.id == action.channel || it.number == action.channel || it.callSign.equals(action.channel, true))
            }
            return state.tune(channel)
        }
    }
    if (item.mediaType.canPlay) return Page.Play(item)
    val resolved = preparePlayback(item.serverId, item.id, null, getSettings().transcodeQuality)
    return Page.Play(requireNotNull(resolved.detail).item)
}

@Composable
internal fun PendingLink(model: LibraryModel, state: LibraryState) {
    val raw = model.pendingLink ?: return
    if (model.saving) return
    val engine = model.engine
    var target by remember(raw) { mutableStateOf<UserProfile?>(null) }
    val pin = remember(raw) { TextFieldState() }
    LaunchedEffect(raw, state.profile.id) {
        try {
            val host = android.net.Uri.parse(raw).host
            if (host in listOf("stop", "admin")) {
                if (host == "stop") model.music.stop()
                if (model.navigation.lastOrNull() is Page.Play) model.navigation.removeAt(model.navigation.lastIndex)
                if (host == "admin") { model.navigation.clear(); model.tab = Tab.SETTINGS }
                model.pendingLink = null
                return@LaunchedEffect
            }
            val action = nativeCall { engine.parseDeepLink(raw) }
            action.profileName?.let { requested ->
                val user = state.profiles.firstOrNull { it.id == requested || it.plexHomeUuid == requested }
                    ?: state.profiles.single { it.name.equals(requested, true) }
                if (user.id != state.profile.id) { target = user; return@LaunchedEffect }
            }
            val page = nativeCall { engine.destination(action, state) }
            ensureActive()
            model.navigation.clear()
            model.tab = Tab.HOME
            if (page != null) model.navigation.add(page) else model.reload()
            model.pendingLink = null
        } catch (e: Exception) {
            ensureActive()
            model.pendingLink = null
            model.saveError = "Couldn’t open this Cinlum link. Check the profile, server and media."
        }
    }
    target?.let { user ->
        AlertDialog(onDismissRequest = { model.pendingLink = null }, title = { Text("Switch to ${user.name}?") },
            text = { if (user.isPinProtected) SecretField("Profile PIN", pin) },
            dismissButton = { TextButton({ model.pendingLink = null }) { Text("Cancel") } },
            confirmButton = { TextButton({
                val secret = pin.text.toString().ifBlank { null }
                model.change { switchProfileAuthenticated(user.id, secret) }
            }, enabled = !user.isPinProtected || pin.text.isNotBlank()) { Text("Continue") } })
    }
}

@Composable
internal fun LinkCode(link: String) {
    var visible by remember(link) { mutableStateOf(false) }
    TextButton({ visible = !visible }) { Text(if (visible) "Hide link" else "Show link and QR code") }
    if (visible) {
        androidx.compose.foundation.text.selection.SelectionContainer { Text(link) }
        Load({
            val matrix = com.google.zxing.qrcode.QRCodeWriter().encode(link, com.google.zxing.BarcodeFormat.QR_CODE,
                640, 640, mapOf(com.google.zxing.EncodeHintType.CHARACTER_SET to "UTF-8"))
            val pixels = IntArray(matrix.width * matrix.height) { index ->
                if (matrix[index % matrix.width, index / matrix.width]) android.graphics.Color.BLACK else android.graphics.Color.WHITE
            }
            android.graphics.Bitmap.createBitmap(pixels, matrix.width, matrix.height, android.graphics.Bitmap.Config.ARGB_8888)
        }) { bitmap ->
            androidx.compose.foundation.Image(bitmap.asImageBitmap(), "Cinlum link QR code", Modifier.size(240.dp))
        }
    }
}
