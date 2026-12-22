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

import androidx.compose.foundation.text.input.TextFieldState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle

@Composable
internal fun CompanionListener(model: LibraryModel, profile: String) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val settings = model.settings ?: return
    LaunchedEffect(lifecycle, profile, settings.companionRemoteEnabled, settings.companionRemotePort) {
        if (!settings.companionRemoteEnabled) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            try {
                model.pairingCode = model.engine.configureCompanionRemote(true, settings.companionRemotePort)
                awaitCancellation()
            } catch (_: CinlumException) {
                model.saveError = "Couldn’t start Companion Remote. Check the port."
            } finally {
                model.pairingCode = null
                model.engine.configureCompanionRemote(false, settings.companionRemotePort)
            }
        }
    }
}

@Composable
fun Services(model: LibraryModel) {
    val prefs = model.settings ?: return
    var seerr by remember { mutableStateOf(prefs.seerrUrl.orEmpty()) }
    var allowHttp by remember(seerr) { mutableStateOf(prefs.seerrHttpAllowedUrl == seerr) }
    val api = remember { TextFieldState(prefs.seerrApiKey.orEmpty()) }
    val trakt = remember { TextFieldState(prefs.traktClientId.orEmpty()) }
    val traktTokenField = remember { TextFieldState(prefs.traktToken.orEmpty()) }
    val simkl = remember { TextFieldState(prefs.simklToken.orEmpty()) }
    val mal = remember { TextFieldState(prefs.malToken.orEmpty()) }
    val ani = remember { TextFieldState(prefs.anilistToken.orEmpty()) }
    val scores = remember { TextFieldState(prefs.mdblistApiKey.orEmpty()) }
    var relay by remember { mutableStateOf(prefs.watchTogetherRelayUrl) }
    var port by remember { mutableStateOf(prefs.companionRemotePort.toString()) }
    val insecure = seerr.trim().startsWith("http://", true)
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        item { Section("Companion Remote") }
        item { Caption("Allow paired playback commands over unencrypted WebSocket on all interfaces while Cinlum is visible. Use only on a trusted network.") }
        item { Field("Port", port) { port = it } }
        item {
            val enabled = prefs.companionRemoteEnabled
            PrimaryAction(if (enabled) "Disable remote" else "Enable remote",
                enabled = !model.saving && (enabled || port.toIntOrNull() in 1..65535)) {
                model.updateSettings { copy(companionRemoteEnabled = !enabled,
                    companionRemotePort = if (enabled) companionRemotePort else port.toUShort()) }
            }
            model.pairingCode?.let { Text("Pairing code $it · Port ${prefs.companionRemotePort}") }
        }
        item { Section("Playback") }
        item {
            FilterChip(prefs.autoPlayNext, { model.updateSettings { copy(autoPlayNext = !autoPlayNext) } },
                { Text("Autoplay next episode") })
        }
        items(listOf(MarkerKind.INTRO, MarkerKind.RECAP, MarkerKind.CREDITS)) { kind ->
            Text(kind.name.lowercase().replaceFirstChar { it.uppercase() })
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                SkipMode.entries.forEach { mode ->
                    FilterChip(prefs.skipMode(kind) == mode, { model.updateSettings {
                        when (kind) {
                            MarkerKind.INTRO -> copy(skipIntroMode = mode, autoSkipIntro = mode == SkipMode.AUTO_SKIP)
                            MarkerKind.RECAP -> copy(skipRecapMode = mode)
                            else -> copy(skipCreditsMode = mode, autoSkipCredits = mode == SkipMode.AUTO_SKIP)
                        }
                    } }, { Text(mode.name.lowercase().replace('_', ' ')) })
                }
            }
        }
        item { Section("Catalogs and rooms") }
        item { Field("Seerr URL", seerr) { seerr = it } }
        if (insecure) item {
            FilterChip(allowHttp, { allowHttp = !allowHttp }, { Text("Allow unencrypted API key for this URL") })
        }
        item { SecretField("Seerr API key", api) }
        item { SecretField("Trakt client ID", trakt) }
        item { SecretField("Trakt access token", traktTokenField) }
        item { SecretField("AniList token", ani) }
        item { Caption("Simkl and MyAnimeList tokens are stored preferences only. Sync is unavailable.") }
        item { SecretField("Simkl token", simkl) }
        item { SecretField("MyAnimeList token", mal) }
        item { SecretField("MDBList API key", scores) }
        item { Field("Watch Together relay (optional)", relay) { relay = it } }
        item {
            PrimaryAction("Save services", enabled = !model.saving && (!insecure || allowHttp) &&
                (seerr.isBlank() == api.text.isBlank())) {
                val url = seerr.trim().ifEmpty { null }
                val key = api.text.toString().trim().ifEmpty { null }
                val client = trakt.text.toString().trim().ifEmpty { null }
                val token = ani.text.toString().trim().ifEmpty { null }
                val traktAccess = traktTokenField.text.toString().trim().ifEmpty { null }
                val simklAccess = simkl.text.toString().trim().ifEmpty { null }
                val malAccess = mal.text.toString().trim().ifEmpty { null }
                val scoreKey = scores.text.toString().trim().ifEmpty { null }
                val address = relay.trim()
                model.updateSettings { copy(seerrUrl = url, seerrApiKey = key,
                    seerrHttpAllowedUrl = url.takeIf { insecure && allowHttp }, traktClientId = client,
                    traktToken = traktAccess, simklToken = simklAccess, malToken = malAccess,
                    anilistToken = token, mdblistApiKey = scoreKey, watchTogetherRelayUrl = address) }
            }
        }
    }
}

internal fun AppSettings.skipMode(kind: MarkerKind): SkipMode = when (kind) {
    MarkerKind.INTRO, MarkerKind.OPENING_CHAPTER -> skipIntroMode ?: if (autoSkipIntro) SkipMode.AUTO_SKIP else SkipMode.SHOW_BUTTON
    MarkerKind.RECAP -> skipRecapMode ?: SkipMode.SHOW_BUTTON
    MarkerKind.CREDITS -> skipCreditsMode ?: if (autoSkipCredits) SkipMode.AUTO_SKIP else SkipMode.SHOW_BUTTON
    else -> SkipMode.SHOW_BUTTON
}

internal val Hub.homeShelf: Boolean get() = hubKey.lowercase().let { key ->
    key == "continue_watching" || key == "next_up" || key.startsWith("nextup:") ||
        key.startsWith("recent_") || key.startsWith("recentlyadded")
}

internal val LibrarySection.layoutId get() = "$serverId::$id"

internal fun LibraryState.orderedLibraries(settings: AppSettings?): List<LibrarySection> {
    val order = settings?.sidebarLibraryOrder.orEmpty().withIndex().associate { it.value to it.index }
    return libraries.sortedBy { order[it.layoutId] ?: Int.MAX_VALUE }
}

internal fun LibraryState.visibleCatalog(settings: AppSettings?) = copy(
    hubs = orderedHubs(this, settings).filterNot { it.id in settings?.hiddenHomeSections.orEmpty() },
    libraries = orderedLibraries(settings).filterNot { it.layoutId in settings?.hiddenSidebarItems.orEmpty() }
)

internal fun orderedHubs(state: LibraryState, settings: AppSettings?): List<Hub> {
    val order = settings?.homeSectionOrder.orEmpty().withIndex().associate { it.value to it.index }
    return state.hubs.filter { it.homeShelf }.sortedBy { order[it.id] ?: Int.MAX_VALUE }
}

@Composable
fun CustomizeHome(model: LibraryModel, state: LibraryState) {
    val settings = model.settings ?: return
    val shelves = orderedHubs(state, settings).distinctBy { it.id }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Section("Accent color")
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                mapOf("Gold" to "#E5A00D", "Blue" to "#4684DF", "Teal" to "#008E83",
                    "Rose" to "#D75580", "Violet" to "#9068D6").forEach { (name, value) ->
                    FilterChip(settings.accentHex == value, { model.updateSettings { copy(accentHex = value) } },
                        { Text(name) })
                }
            }
        }
        item { Section("Library shortcuts") }
        items(shortcuts) { shortcut ->
            val hidden = shortcut.id in settings.hiddenSidebarItems
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(!hidden, {
                    model.updateSettings { copy(hiddenSidebarItems = if (hidden) hiddenSidebarItems - shortcut.id
                        else hiddenSidebarItems + shortcut.id) }
                })
                Text(shortcut.page.title)
            }
        }
        val libraries = state.orderedLibraries(settings)
        if (libraries.isNotEmpty()) item { Section("Libraries") }
        items(libraries.size) { i ->
            val library = libraries[i]
            val hidden = library.layoutId in settings.hiddenSidebarItems
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(!hidden, {
                    model.updateSettings { copy(hiddenSidebarItems = if (hidden) hiddenSidebarItems - library.layoutId
                        else hiddenSidebarItems + library.layoutId) }
                })
                Column(Modifier.weight(1f)) {
                    Text(library.title)
                    Caption(library.serverName)
                }
                for (delta in listOf(-1, 1)) TextButton({
                    val keys = libraries.map { it.layoutId }.toMutableList()
                    java.util.Collections.swap(keys, i, i + delta)
                    model.updateSettings { copy(sidebarLibraryOrder = keys + sidebarLibraryOrder.filterNot { it in keys }) }
                }, enabled = i + delta in libraries.indices && !model.saving) { Text(if (delta < 0) "Up" else "Down") }
            }
        }
        item { Section("Home shelves") }
        if (state.servers.isNotEmpty()) item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox("featured" !in settings.hiddenHomeSections, { visible ->
                    model.updateSettings { copy(hiddenHomeSections = if (visible) hiddenHomeSections - "featured"
                        else hiddenHomeSections + "featured") }
                })
                Text("Featured Banner")
            }
        }
        if (shelves.isEmpty()) item { Caption("Available shelves appear after connecting a server.") }
        items(shelves.size) { i ->
            val shelf = shelves[i]
            val hidden = shelf.id in settings.hiddenHomeSections
            Row(verticalAlignment = Alignment.CenterVertically) {
                Checkbox(!hidden, {
                    model.updateSettings { copy(hiddenHomeSections = if (hidden) hiddenHomeSections - shelf.id
                        else hiddenHomeSections + shelf.id) }
                })
                Text(shelf.title, Modifier.weight(1f))
                for (delta in listOf(-1, 1)) TextButton({
                    val keys = shelves.map { it.id }.toMutableList()
                    java.util.Collections.swap(keys, i, i + delta)
                    model.updateSettings { copy(homeSectionOrder = keys + homeSectionOrder.filterNot { it in keys }) }
                }, enabled = i + delta in shelves.indices && !model.saving) { Text(if (delta < 0) "Up" else "Down") }
            }
        }
    }
}

@Composable
fun TransferSettings(model: LibraryModel) {
    val clipboard = androidx.compose.ui.platform.LocalContext.current.getSystemService(android.content.ClipboardManager::class.java)
    var pending by remember { mutableStateOf<String?>(null) }
    var message by remember { mutableStateOf<String?>(null) }
    val run = rememberAction()
    Section("Settings transfer")
    Caption("Server credentials, service keys and local connection settings stay on this device.")
    FlowRow {
        TextButton({ run {
            val text = nativeCall { model.engine.exportSettingsJson() }
            clipboard.setPrimaryClip(android.content.ClipData.newPlainText("Cinlum settings", text))
            message = "Settings copied."
        } }) { Text("Copy settings") }
        TextButton({
            pending = clipboard.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
                ?.takeIf { it.length in 2..262144 }
            if (pending == null) message = "Copy settings JSON first."
        }) { Text("Import from clipboard") }
    }
    message?.let { Caption(it) }
    pending?.let { json ->
        AlertDialog(onDismissRequest = { pending = null }, title = { Text("Replace profile preferences?") },
            text = { Text("Import playback and appearance settings from the clipboard.") },
            dismissButton = { TextButton({ pending = null }) { Text("Cancel") } },
            confirmButton = { TextButton({ pending = null; message = null; model.importSettings(json) }) { Text("Import") } })
    }
}
