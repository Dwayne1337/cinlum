package com.cinlum.android

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import uniffi.cinlum_core.*

internal data class AdminRequest(val question: String, val execute: suspend CinlumEngine.() -> Unit)

@Composable
fun Controls(engine: CinlumEngine, server: ServerConnection) {
    if (!server.hasControls) return
    var revision by remember(server.id) { mutableIntStateOf(0) }
    val run = rememberAction()
    key(server.id, revision) {
        Load({ engine.adminGetDashboard(server.id) }) { dashboard ->
            AdminPanel(dashboard, { revision++ }) { request ->
                run {
                    nativeCall { request.execute(engine) }
                    revision++
                }
            }
        }
    }
}

@Composable
internal fun AdminPanel(data: AdminDashboardSnapshot, refresh: () -> Unit, submit: (AdminRequest) -> Unit) {
    val id = data.serverId
    var pending by remember { mutableStateOf<AdminRequest?>(null) }
    val ask: (AdminRequest) -> Unit = { pending = it }
    val tabs = listOf("Activity", "Libraries", "Users", "History")
    var tab by rememberSaveableAdminTab(id)
    Column(Modifier.fillMaxWidth()) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            tabs.forEach { name -> FilterChip(tab == name, { tab = name }, { Text(name) }) }
            TextButton(refresh) { Text("Refresh") }
        }
        key(tab) {
            Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when (tab) {
                    "Activity" -> {
                        Section("Active sessions · " + data.activeSessions.size)
                        data.activeSessions.forEach { session ->
                            Text(session.title + " · " + session.userName)
                            Caption(listOfNotNull(session.subtitle, session.libraryTitle, session.playerName,
                                session.playerState, session.location, "${session.bandwidthKbps} kbps",
                                if (session.isTranscoding) "Transcoding" else "Direct").joinToString(" · "))
                            if (session.sessionId.isNotBlank()) TextButton({
                                ask(AdminRequest("Stop ${session.userName}’s playback of ${session.title}?") {
                                    adminTerminateSession(id, session.sessionId, "Stopped by the server administrator")
                                })
                            }) { Text("Stop playback") }
                        }
                        Section("Server tasks")
                        if (!data.activitiesLoaded) Caption("Activity unavailable")
                        else if (data.activities.isEmpty()) Caption("No active tasks")
                        data.activities.forEach { Caption("${it.title} · ${it.subtitle} · ${it.progress.toInt()}%") }
                    }
                    "Libraries" -> {
                        data.libraries.forEach { library ->
                            Text(library.title)
                            FlowRow {
                                TextButton({ ask(AdminRequest("Scan ${library.title}?") {
                                    adminScanLibrary(id, library.id, false)
                                }) }) { Text("Scan") }
                                TextButton({ ask(AdminRequest("Refresh all metadata in ${library.title}?") {
                                    adminScanLibrary(id, library.id, true)
                                }) }) { Text("Refresh metadata") }
                                TextButton({ ask(AdminRequest("Permanently empty trash in ${library.title}?") {
                                    adminEmptyTrash(id, library.id)
                                }) }) { Text("Empty trash") }
                            }
                        }
                        Section("Maintenance")
                        for ((code, name) in mapOf("optimize" to "Optimize database", "clean_bundles" to "Clean bundles")) {
                            OutlinedButton({ ask(AdminRequest("$name on ${data.serverName}?") {
                                adminRunMaintenance(id, code)
                            }) }) { Text(name) }
                        }
                    }
                    "Users" -> {
                        val editable = data.shareableSectionsLoaded && data.sharedServersLoaded
                        if (!editable) Caption("Refresh to load library sharing before changing access.")
                        if (editable) UserEditor(data, null, true, ask)
                        data.users.forEach { user -> key(user.userId) { UserEditor(data, user, editable, ask) } }
                    }
                    "History" -> {
                        Section("Recent plays · ${data.totalHistoryCount} total")
                        if (!data.historyLoaded) Caption("History unavailable")
                        data.recentHistory.forEach {
                            Text(it.title + " · " + it.userName)
                            Caption(java.time.Instant.ofEpochSecond(it.viewedAtEpoch).atZone(java.time.ZoneId.systemDefault())
                                .format(java.time.format.DateTimeFormatter.ofPattern("MMM d, yyyy HH:mm")))
                        }
                    }
                }
            }
        }
    }
    pending?.let { request ->
        AlertDialog(onDismissRequest = { pending = null }, title = { Text(request.question) },
            text = { Text("Server · ${data.serverName}") },
            confirmButton = { TextButton({ pending = null; submit(request) }) { Text("Confirm") } },
            dismissButton = { TextButton({ pending = null }) { Text("Cancel") } })
    }
}

@Composable
private fun rememberSaveableAdminTab(server: String) =
    androidx.compose.runtime.saveable.rememberSaveable(server) { mutableStateOf("Activity") }

@Composable
private fun UserEditor(data: AdminDashboardSnapshot, user: AdminManagedUser?, editable: Boolean,
    ask: (AdminRequest) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    val id = data.serverId
    Entry(user?.name ?: "Create managed user", when {
        user == null -> "Choose libraries and an optional PIN"
        user.isAdmin -> "Administrator"
        user.isManaged -> "Managed user"
        else -> "Shared user"
    }) { expanded = !expanded }
    if (!expanded) return
    var name by remember { mutableStateOf("") }
    if (user == null) Field("Name", name) { name = it }
    val pin = remember { TextFieldState() }
    val current = remember { TextFieldState() }
    val needsCurrent = user?.isAdmin == true && user.isPinProtected
    if (needsCurrent) SecretField("Current Plex PIN", current)
    if (user == null || user.isAdmin || user.isManaged) SecretField("New four-digit Plex PIN", pin)
    fun valid(value: String) = value.length == 4 && value.all { it in '0'..'9' }
    val next = pin.text.toString()
    val old = current.text.toString().takeIf { needsCurrent }
    if (user != null && (user.isManaged || user.isAdmin)) {
        FlowRow {
            TextButton({ ask(AdminRequest("Set the Plex PIN for ${user.name}?") {
                adminSetProfilePin(id, user.uuid, next, old)
            }) }, enabled = valid(next) && (old == null || valid(old))) { Text("Save PIN") }
            if (user.isPinProtected) TextButton({ ask(AdminRequest("Remove the Plex PIN for ${user.name}?") {
                adminSetProfilePin(id, user.uuid, null, old)
            }) }, enabled = old == null || valid(old)) { Text("Remove PIN") }
        }
    }
    if (user?.isAdmin == true) return
    if (editable && (user == null || user.isManaged || user.sharedServerId != null)) {
        val sections = data.shareableSections.ifEmpty { user?.sections.orEmpty() }
        var selected by remember { mutableStateOf(user?.sections.orEmpty().filter { it.isShared }.map { it.sectionId }.toSet()) }
        Section("Library access")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            sections.forEach { section ->
                val key = section.sectionId
                FilterChip(key in selected, { selected = if (key in selected) selected - key else selected + key },
                    { Text(section.title) })
            }
        }
        val ids = selected.sorted()
        if (user == null) {
            OutlinedButton({ ask(AdminRequest("Create managed user ${name.trim()} with ${ids.size} libraries?") {
                adminCreateManagedUserWithPin(id, name.trim(), ids, next.ifEmpty { null })
            }) }, enabled = name.isNotBlank() && (next.isEmpty() || valid(next))) { Text("Create user") }
        } else if (user.sharedServerId == null) {
            OutlinedButton({ ask(AdminRequest("Share ${ids.size} libraries with ${user.name}?") {
                adminCreateUserShare(id, user.userId, ids)
            }) }, enabled = ids.isNotEmpty()) { Text("Share libraries") }
        } else {
            var access by remember { mutableStateOf(AdminUserAccessUpdate(requireNotNull(user.sharedServerId),
                emptyList(), user.allowSync, user.allowChannels, user.allowTuners, user.allowCameraUpload,
                user.allowSubtitleAdmin, user.filterMovies, user.filterTelevision, user.filterMusic)) }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                FilterChip(access.allowSync, { access = access.copy(allowSync = !access.allowSync) }, { Text("Downloads") })
                FilterChip(access.allowChannels, { access = access.copy(allowChannels = !access.allowChannels) }, { Text("Channels") })
                FilterChip(access.allowTuners, { access = access.copy(allowTuners = !access.allowTuners) }, { Text("Live TV") })
                FilterChip(access.allowCameraUpload, { access = access.copy(allowCameraUpload = !access.allowCameraUpload) }, { Text("Camera uploads") })
                FilterChip(access.allowSubtitleAdmin, { access = access.copy(allowSubtitleAdmin = !access.allowSubtitleAdmin) }, { Text("Manage subtitles") })
            }
            Field("Movie filter", access.filterMovies) { access = access.copy(filterMovies = it) }
            Field("TV filter", access.filterTelevision) { access = access.copy(filterTelevision = it) }
            Field("Music filter", access.filterMusic) { access = access.copy(filterMusic = it) }
            OutlinedButton({ ask(AdminRequest("Update ${user.name}’s permissions and share ${ids.size} libraries?") {
                adminUpdateUserAccess(id, access.copy(librarySectionIds = ids))
            }) }) { Text("Update access") }
        }
    }
    if (user?.isManaged == true) TextButton({ ask(AdminRequest("Permanently delete managed user ${user.name}?") {
        adminDeleteManagedUser(id, user.userId)
    }) }) { Text("Delete managed user") }
}
