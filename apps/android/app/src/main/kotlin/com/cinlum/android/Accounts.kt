package com.cinlum.android

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.TextObfuscationMode
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountCircle
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import uniffi.cinlum_core.*

@Composable
private fun Form(content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp), content = content)
}

@Composable
private fun SetupForm(content: @Composable ColumnScope.() -> Unit) {
    Box(Modifier.fillMaxSize().imePadding().verticalScroll(rememberScrollState()).padding(vertical = 24.dp),
        contentAlignment = Alignment.Center) {
        Column(Modifier.widthIn(max = 480.dp).fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(16.dp), content = content)
    }
}

@Composable
internal fun Field(label: String, text: String, change: (String) -> Unit) {
    OutlinedTextField(text, change, Modifier.fillMaxWidth(), label = { Text(label) }, singleLine = true, shape = cardShape)
}

@Composable
internal fun SecretField(label: String, state: TextFieldState) {
    OutlinedSecureTextField(state, Modifier.fillMaxWidth(), label = { Text(label) }, shape = cardShape,
        textObfuscationMode = TextObfuscationMode.Hidden)
}

@Composable
private fun Members(users: List<UserProfile>, current: String?, select: (UserProfile, String?) -> Unit) {
    var protected by remember { mutableStateOf<UserProfile?>(null) }
    users.forEach { user ->
        val hint = when {
            user.id == current -> "Current profile"
            user.isPinProtected -> "PIN required"
            else -> ""
        }
        Entry(user.name, hint, Icons.Outlined.AccountCircle) {
            if (user.id != current) {
                if (user.isPinProtected) protected = user else select(user, null)
            }
        }
    }
    protected?.let { user ->
        val pin = remember { TextFieldState() }
        AlertDialog(onDismissRequest = { protected = null }, title = { Text(user.name) },
            text = { SecretField("PIN", pin) },
            confirmButton = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Button({ protected = null; select(user, pin.text.toString()) },
                        modifier = Modifier.fillMaxWidth(), enabled = pin.text.isNotBlank()) { Text("Continue") }
                    OutlinedButton({ protected = null }, modifier = Modifier.fillMaxWidth()) { Text("Cancel") }
                }
            })
    }
}

@Composable
fun Profiles(model: LibraryModel, state: LibraryState) = Form {
    var name by remember { mutableStateOf("") }
    val pin = remember { TextFieldState() }
    Caption("Each Cinlum profile has its own servers and libraries. Change Plex members in Servers.")
    Members(state.profiles, state.profile.id) { user, code ->
        model.change { switchProfileAuthenticated(user.id, code) }
    }
    LinkCode(model.engine.buildProfileDeepLink(state.profile.name))
    Section("New profile")
    Field("Name", name) { name = it }
    SecretField("PIN (optional)", pin)
    PrimaryAction("Create and switch", enabled = name.isNotBlank() && !model.saving) {
        val code = pin.text.toString().ifBlank { null }
        val title = name.trim()
        model.change {
            val user = createProfile(title, null, null, code)
            switchProfileAuthenticated(user.id, code)
        }
    }
}

@Composable
fun Servers(model: LibraryModel, state: LibraryState, open: (Page) -> Unit) = Form {
    var removing by remember { mutableStateOf<ServerConnection?>(null) }
    PrimaryAction("Add server", icon = Icons.Outlined.Add) { open(Page.Connect()) }
    if (state.links.isNotEmpty()) Section("Plex accounts")
    state.links.forEach { link ->
        Entry(link.accountName, "Watching as " + link.memberName) { open(Page.Connect(link)) }
    }
    state.servers.forEach { server ->
        Surface(shape = cardShape, modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.padding(16.dp)) {
                Section(server.name)
                Caption(server.serverType.label)
                FlowRow {
                    if (server.hasControls) TextButton({ open(Page.Controls(server)) }) { Text("Controls") }
                    TextButton({ removing = server }) { Text("Disconnect", color = MaterialTheme.colorScheme.error) }
                }
            }
        }
    }
    removing?.let { server ->
        AlertDialog(onDismissRequest = { removing = null }, title = { Text("Disconnect " + server.name + "?") },
            text = { Text("Its libraries will be removed from " + state.profile.name + ".") },
            confirmButton = {
                Button({ removing = null; model.change { removeServer(server.id) } }) { Text("Disconnect") }
            },
            dismissButton = { TextButton({ removing = null }) { Text("Cancel") } })
    }
}

val ServerType.label get() = when (this) {
    ServerType.PLEX -> "Plex"
    ServerType.JELLYFIN -> "Jellyfin"
    ServerType.EMBY -> "Emby"
}

@Composable
fun Connect(model: LibraryModel, page: Page.Connect) = SetupForm {
    if (page.account != null) {
        Plex(model, page.account)
        return@SetupForm
    }
    Text(page.title, Modifier.fillMaxWidth(), textAlign = TextAlign.Center,
        style = MaterialTheme.typography.headlineMedium)
    var provider by remember { mutableStateOf(ServerType.PLEX) }
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().background(colors.surfaceContainer, cardShape).padding(3.dp).selectableGroup()) {
        for (service in ServerType.entries) {
            val active = service == provider
            Box(Modifier.weight(1f).clip(cardShape)
                .background(if (active) colors.surface else colors.surfaceContainer)
                .selectable(active, enabled = !model.saving, role = Role.Tab) {
                    model.saveError = null
                    provider = service
                }.heightIn(min = 44.dp), contentAlignment = Alignment.Center) {
                Text(service.label, style = MaterialTheme.typography.labelLarge)
            }
        }
    }
    // Discard credentials, discovery and pending authentication on a provider switch.
    key(provider) {
        if (provider == ServerType.PLEX) {
            var signingIn by remember { mutableStateOf(false) }
            if (signingIn) Plex(model, null) else {
                Text("Sign in to find your Plex servers and shared libraries, then choose a Plex Home profile.",
                    textAlign = TextAlign.Center, color = colors.onSurfaceVariant)
                PrimaryAction("Sign In with Plex", icon = Icons.Outlined.AccountCircle,
                    modifier = Modifier.fillMaxWidth()) { signingIn = true }
            }
        } else {
            ServerCredentials(model, provider)
        }
    }
}

@Composable
private fun ServerCredentials(model: LibraryModel, provider: ServerType) {
    var url by remember { mutableStateOf("") }
    var user by remember { mutableStateOf("") }
    val password = remember { TextFieldState() }
    val address = url.trim().trimEnd('/')
    val valid = address.startsWith("https://") || address.startsWith("http://")
    var scanning by remember { mutableStateOf(false) }
    var discovered by remember { mutableStateOf(emptyList<DiscoveredServer>()) }
    var message by remember { mutableStateOf<String?>(null) }
    var quick by remember { mutableStateOf(false) }
    var code by remember { mutableStateOf<String?>(null) }

    if (quick) {
        LaunchedEffect(address) {
            try {
                val session = nativeCall { model.engine.jellyfinStartQuickConnect(address) }
                code = session.code
                repeat(60) {
                    delay(2000)
                    if (nativeCall { model.engine.jellyfinPollQuickConnect(address, session.secret) } != null) {
                        ensureActive()
                        model.navigation.clear()
                        model.reload(reset = true)
                        return@LaunchedEffect
                    }
                }
                message = "Code expired. Try again."
            } catch (e: Exception) {
                ensureActive()
                message = e.userMessage()
            }
            quick = false
        }
        code?.let { Section("Quick Connect Code: $it") } ?: CircularProgressIndicator()
        TextButton(onClick = { quick = false }) { Text("Cancel Quick Connect") }
        return
    }

    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(Modifier.weight(1f)) { Field("Server URL", url) { url = it } }
        TextButton(enabled = !scanning && !model.saving, onClick = {
            message = null
            discovered = emptyList()
            scanning = true
        }) { Text(if (scanning) "Scanning…" else "Scan LAN") }
    }
    if (scanning) LaunchedEffect(provider) {
        try {
            discovered = nativeCall { model.engine.discoverLocalJellyfinServers() }.filter { it.serverType == provider }
            if (discovered.isEmpty()) message = "No ${provider.label} servers found. Enter the server URL instead."
        } catch (e: Exception) {
            ensureActive()
            message = e.userMessage()
        }
        scanning = false
    }
    Caption("Enter the full URL, including http:// or https:// and the port. Scanning requires local network access.")
    discovered.forEach { server ->
        Entry(server.name, server.address, ServersIcon) { url = server.address }
    }
    Field("Username", user) { user = it }
    SecretField("Password", password)
    PrimaryAction("Connect", enabled = !model.saving && user.isNotBlank() && valid,
        modifier = Modifier.fillMaxWidth()) {
        val username = user.trim()
        val secret = password.text.toString()
        model.change { connectJellyfinOrEmby(address, username, secret, provider) }
    }
    if (provider == ServerType.JELLYFIN) {
        OutlinedButton(onClick = {
            code = null
            message = null
            quick = true
        }, enabled = valid && !model.saving && !scanning, shape = cardShape, modifier = Modifier.fillMaxWidth()) {
            Text("Quick Connect")
        }
    }
    message?.let { Caption(it) }
}

@Composable
private fun Plex(model: LibraryModel, account: LinkedPlexAccount?) {
    var attempt by remember { mutableIntStateOf(0) }
    var auth by remember { mutableStateOf<PlexPinAuth?>(null) }
    var link by remember { mutableStateOf<PlexLink?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(attempt) {
        auth = null
        error = null
        try {
            if (account != null) {
                link = nativeCall { model.engine.editPlexLink(account.id) }
                return@LaunchedEffect
            }
            val pin = nativeCall { model.engine.plexStartPinAuth() }
            auth = pin
            repeat(180) {
                delay(1000)
                val result = nativeCall { model.engine.pollPlexLink(pin.pinId) }
                if (result != null) {
                    link = result
                    return@LaunchedEffect
                }
            }
            error = "Code expired."
        } catch (e: Exception) {
            ensureActive()
            error = e.userMessage()
        }
    }
    val session = link
    val code = auth
    when {
        error != null -> Failure(error!!) { attempt++ }
        session != null -> {
            Section("Choose a Plex member")
            Caption(session.accountName())
            Members(session.profiles(), account?.memberId) { user, pin ->
                model.change { selectPlexMember(session, user.id, pin) }
            }
        }
        code != null -> PlexCode(code)
        else -> CircularProgressIndicator()
    }
}

@Composable
internal fun PlexCode(code: PlexPinAuth) {
    val handler = LocalUriHandler.current
    var browserUnavailable by remember(code) { mutableStateOf(false) }
    Caption("Sign in at plex.tv/link with this code, then return to Cinlum.")
    Text(code.code, style = MaterialTheme.typography.headlineLarge)
    if (browserUnavailable) Caption("No browser available. Use plex.tv/link on another device.")
    PrimaryAction("Open Plex") {
        browserUnavailable = try {
            handler.openUri(code.authUrl)
            false
        } catch (_: IllegalArgumentException) {
            true
        }
    }
}

@Composable
fun Controls(engine: CinlumEngine, server: ServerConnection) {
    if (!server.hasControls) return
    Load({ engine.adminGetDashboard(server.id) }) { dashboard ->
        Form {
            Section("Active sessions · " + dashboard.activeSessions.size)
            dashboard.activeSessions.forEach {
                Caption(listOfNotNull(it.userName, it.title, it.libraryTitle).joinToString(" · "))
            }
            Section("Libraries")
            val scope = rememberCoroutineScope()
            var status by remember { mutableStateOf<String?>(null) }
            status?.let { Caption(it) }
            dashboard.libraries.forEach { library ->
                Entry(library.title, "Scan library") {
                    scope.launch {
                        try {
                            nativeCall { engine.adminScanLibrary(server.id, library.id, false) }
                            status = "Scan requested for " + library.title
                        } catch (e: CinlumException) { status = e.userMessage() }
                    }
                }
            }
        }
    }
}
