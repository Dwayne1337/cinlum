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

internal fun WatchTogetherRoomState.sameMedia(other: WatchTogetherRoomState?) =
    other != null && other.isConnected && roomCode == other.roomCode && relayUrl == other.relayUrl &&
        selfPeerId == other.selfPeerId && mediaEpoch == other.mediaEpoch

@Composable
fun Party(model: LibraryModel, open: (Page) -> Unit) {
    val engine = model.engine
    val profile = model.library?.profile ?: return
    var name by remember { mutableStateOf(profile.name) }
    var code by remember { mutableStateOf("") }
    var shared by remember { mutableStateOf(false) }
    var room by remember { mutableStateOf(engine.wtState()) }
    var notice by remember { mutableStateOf<String?>(null) }
    var recent by remember { mutableStateOf(emptyList<RecentWatchRoom>()) }
    LaunchedEffect(profile.id) {
        while (isActive) {
            room = engine.wtState()
            engine.wtDrainEvents().lastOrNull { it.message != null }?.let { notice = it.message }
            delay(500)
        }
    }
    LaunchedEffect(room?.roomCode) {
        try { recent = nativeCall { engine.wtListRecentRooms() } } catch (_: CinlumException) { recent = emptyList() }
    }
    Column {
        val run = rememberAction()
        val current = room
        notice?.let { Caption(it) }
        LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (current == null) {
                item { Field("Display name", name) { name = it } }
                item { FilterChip(shared, { shared = !shared }, { Text("Everyone can control playback") }) }
                item { PrimaryAction("Create room", enabled = name.isNotBlank()) { run {
                    room = nativeCall { engine.wtCreateRoom(name.trim(), shared) }
                } } }
                item { Field("Room code", code) { code = it } }
                item { OutlinedButton({ run {
                    room = nativeCall { engine.wtJoinRoom(code.trim(), name.trim(), false) }
                } }, enabled = code.isNotBlank() && name.isNotBlank()) { Text("Join room") } }
                if (recent.isNotEmpty()) item { Section("Recent rooms") }
                items(recent) { row ->
                    Entry(row.formattedCode, row.lastTitle.orEmpty()) { run {
                        room = nativeCall { engine.wtRejoinRoom(row.code, row.relayUrl.orEmpty(), name.trim(), false) }
                    } }
                    TextButton({ run {
                        nativeCall { engine.wtRemoveRecentRoom(row.code, row.relayUrl) }
                        recent = recent - row
                    } }) { Text("Forget") }
                }
            } else {
                item {
                    Section(current.formattedCode)
                    Caption(current.relayName + " · " + current.phase)
                    Caption(current.currentTitle ?: "The host can choose a movie or episode from its Options.")
                }
                if (current.currentTitle != null) item {
                    key(current.mediaEpoch) {
                        Load({ engine.searchRoomCopies(current.currentTitle.orEmpty(), "", "") }) { result ->
                            val rows = result.movies + result.episodes
                            if (rows.isEmpty()) Caption("No copies found. Select a matching copy from your library.")
                            rows.forEach { media ->
                                Entry(media.title, media.serverName) { open(Page.Play(media, room = current)) }
                            }
                        }
                    }
                }
                if (current.isHost) item {
                    FilterChip(current.isLocked, { engine.wtToggleLock(!current.isLocked) }, { Text("Lock room") })
                    FilterChip(current.sharedControl, { engine.wtSetSharedControl(!current.sharedControl) },
                        { Text("Shared control") })
                }
                items(current.participants) { peer ->
                    Text(peer.displayName + if (peer.isHost) " · Host" else "")
                    Caption(peer.playerState)
                    if (current.isHost && peer.peerId != current.selfPeerId) Row {
                        TextButton({ engine.wtTransferHost(peer.peerId) }) { Text("Make host") }
                        TextButton({ engine.wtKickParticipant(peer.peerId) }) { Text("Remove") }
                    }
                }
                item {
                    TextButton({ engine.wtLeaveRoom(); room = null }) { Text("Leave room") }
                    if (current.isHost) TextButton({ engine.wtEndRoom(); room = null }) { Text("End room") }
                }
            }
        }
    }
}
