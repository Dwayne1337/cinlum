package com.cinlum.android

import android.os.Bundle
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.activity.ComponentActivity
import androidx.core.view.WindowCompat
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.graphics.luminance
import androidx.compose.material.icons.outlined.*
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.lerp
import uniffi.cinlum_core.*

class MainActivity : ComponentActivity() {
    private val model by viewModels<LibraryModel>()

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        model.acceptLink(intent)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) model.acceptLink(intent)
        enableEdgeToEdge()
        setContent {
            val mode = if (model.navigation.lastOrNull() is Page.Play) ThemeMode.DARK else model.theme
            val base = palette(mode, isSystemInDarkTheme())
            val accent = model.settings?.accentHex
            val colors = remember(base, accent) {
                val custom = accent?.takeIf { it != "#E5A00D" && it.matches(Regex("#[0-9a-fA-F]{6}")) }
                if (custom == null) base else {
                    val tint = Color(android.graphics.Color.parseColor(custom))
                    base.copy(primary = tint, onPrimary = if (tint.luminance() > 0.18f) Color.Black else Color.White)
                }
            }
            val light = colors.background.luminance() > 0.5f
            val detail = model.library != null && model.navigation.lastOrNull() is Page.Details
            SideEffect {
                val bars = WindowCompat.getInsetsController(window, window.decorView)
                bars.isAppearanceLightStatusBars = light && !detail
                bars.isAppearanceLightNavigationBars = light
                window.isNavigationBarContrastEnforced = false
            }
            CinlumTheme(colors) {
                Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
                    val safe = WindowInsets.safeDrawing
                    val insets = if (detail) safe.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom) else safe
                    Box(Modifier.windowInsetsPadding(insets).imePadding(), contentAlignment = Alignment.Center) {
                        val state = model.library
                        when {
                            state != null -> key(state.profile.id) { Browse(model, state) }
                            model.error != null -> Failure(model.error!!) { model.reload() }
                            else -> CircularProgressIndicator()
                        }
                        if (detail) {
                            Box(Modifier.align(Alignment.TopCenter).fillMaxWidth().windowInsetsTopHeight(safe)
                                .background(Color.Black.copy(alpha = 0.55f)))
                        }
                    }
                }
            }
        }
    }
}

enum class Tab(val title: String, val icon: ImageVector) {
    HOME("Home", Icons.Outlined.Home), LIBRARIES("Library", LibrariesIcon),
    WATCHLIST("Watchlist", WatchlistIcon), SEARCH("Search", Icons.Outlined.Search), SETTINGS("Settings", Icons.Outlined.Settings)
}

sealed class Page(val title: String) {
    class Library(val section: LibrarySection, val folder: MediaItem? = null) : Page(folder?.title ?: section.title) {
        var query by mutableStateOf(LibraryQuery(section.serverId, section.id, "title", false, false,
            false, null, null, null, folder != null || section.kind == LibraryKind.HOME_VIDEOS, folder?.id, 0, 60))
        var media by mutableStateOf(emptyList<MediaItem>())
        var more by mutableStateOf(true)
        var nextOffset = 0
        val loadedIds = mutableSetOf<Pair<String, String>>()
        var totalCount by mutableStateOf<Int?>(null)
    }
    class Details(val serverId: String, val itemId: String, val preview: MediaItem? = null,
                  val explicit: Boolean = true, val seasonId: String? = null) : Page(preview?.title.orEmpty()) {
        constructor(media: MediaItem, explicit: Boolean = false) :
            this(media.serverId, media.id, media, explicit)
    }
    class Play(val media: MediaItem, val version: String? = null, val download: DownloadItem? = null,
        val channel: LiveTvChannel? = null, val queue: List<MediaItem> = emptyList(),
        val room: WatchTogetherRoomState? = null) : Page(media.title) { var deadline = 0L }
    class CollectionList(val section: LibrarySection) : Page("Collections")
    class CatalogItemPage(val seed: CatalogItem) : Page(seed.title)
    class Person(val person: PersonCredit, val server: String?) : Page(person.name)
    class Tools(val item: MediaItem) : Page(item.title)
    data object Discover : Page("From your servers")
    data object Customize : Page("Customize Home")
    data object Music : Page("Now playing")
    data object Downloads : Page("Downloads")
    data object Live : Page("Live TV")
    data object Explore : Page("Catalogs & requests")
    data object Party : Page("Watch Together")
    data object Services : Page("Services")
    data object Playlists : Page("Playlists")
    class Controls(val server: ServerConnection) : Page(server.name)
    class Connect(val account: LinkedPlexAccount? = null) : Page(account?.accountName ?: "Connect Media Server")
    data object Profiles : Page("Profiles")
    data object Servers : Page("Servers")
}

// Scroll the last row clear of floating video without shortening the whole viewport.
internal val LocalVideoInset = compositionLocalOf { 0.dp }

@Composable
private fun Browse(model: LibraryModel, state: LibraryState) {
    CompanionListener(model, state.profile.id)
    PendingLink(model, state)
    val nav = model.navigation
    val current = nav.lastOrNull()
    val saved = rememberSaveableStateHolder()
    fun pop() {
        saved.removeState(nav.size)
        nav.removeLastOrNull()
    }
    val back: () -> Unit = {
        if (!model.saving) {
            model.saveError = null
            pop()
            if (current is Page.Play) model.reload()
        }
    }
    val open: (Page) -> Unit = { page ->
        if (!model.saving) {
            val destination = if (page is Page.Details && !page.explicit && page.preview != null &&
                playSelectedVideo(page.preview.mediaType, model.settings?.playOnVideoSelect == true)
            ) Page.Play(page.preview) else page
            if (destination is Page.Play) model.playbackStarted(destination.media)
            nav.add(destination)
        }
    }
    val select: (Tab) -> Unit = {
        if (!model.saving) {
            model.saveError = null
            while (nav.isNotEmpty()) pop()
            model.tab = it
        }
    }
    BackHandler(current != null || model.tab != Tab.HOME) {
        if (current != null) back() else select(Tab.HOME)
    }
    if (current is Page.Play && current.media.mediaType == MediaType.TRACK) {
        LaunchedEffect(current) {
            model.minimizedVideo = null
            model.music.start(current, state.profile.id)
            pop()
            if (nav.lastOrNull() != Page.Music) nav.add(Page.Music)
        }
        return
    }
    val video = current as? Page.Play ?: model.minimizedVideo
    val mini = current !is Page.Play && video != null
    val inPiP = rememberPictureInPictureMode()
    var actions by remember { mutableStateOf<MediaItem?>(null) }
    actions?.let { MediaActions(it, model, state, open) { actions = null } }
    val cardActions = remember(model) { CardActions(model) { if (!model.saving) actions = it } }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth >= 760.dp && maxHeight >= 600.dp
        val compact = maxHeight < 500.dp
        val inset = if (wide) 28.dp else 20.dp
        var collapsed by remember(model.tab, current, wide, compact) { mutableStateOf(false) }
        val density = LocalDensity.current
        val threshold = with(density) { 28.dp.toPx() }
        val showTabs = !wide && current !is Page.Connect && current !is Page.Play && current != Page.Music
        val accessibility = LocalContext.current.getSystemService(android.view.accessibility.AccessibilityManager::class.java)
        val thumbnailWidth = minOf(if (compact) 176.dp else 224.dp, (maxWidth - 92.dp).coerceAtLeast(0.dp))
        val thumbnailHeight = thumbnailWidth * (9f / 16f)
        val tabHeight = if (!showTabs) 0.dp else if (compact) 64.dp else 68.dp
        val expansion by animateFloatAsState(if (collapsed) 0f else 1f, tween(240), label = "Navigation")
        // Lift the video before extending the bar into its space. Reversing the
        // animation retracts the bar before lowering the same player beside it.
        val shareRow = mini && showTabs
        val barFraction = if (shareRow) (2 * expansion - 1).coerceAtLeast(0f) else expansion
        val fullWidth = minOf((maxWidth - 24.dp).coerceAtLeast(0.dp), if (compact) 480.dp else 400.dp)
        val tabStart = lerp(12.dp, (maxWidth - fullWidth) / 2, barFraction)
        val tabWidth = lerp(56.dp, fullWidth, barFraction)
        val miniBottom = 8.dp + tabHeight * (2 * expansion).coerceAtMost(1f)
        // Keep the last row clear when the tabs reopen at the end of a list.
        // The column already reserves the tab height, even while collapsed.
        val videoInset = if (mini && !inPiP) thumbnailHeight + 16.dp else 0.dp
        val scrollUnderVideo = current == null || current is Page.Library || current is Page.Details ||
            current is Page.CatalogItemPage || current is Page.Person || current == Page.Explore
        val scroll = remember(model.tab, current, wide, compact, threshold, accessibility) {
            object : NestedScrollConnection {
                private var travel = 0f
                override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
                    if (showTabs && source == NestedScrollSource.UserInput && consumed.y != 0f &&
                        accessibility?.isTouchExplorationEnabled != true) {
                        if (travel * consumed.y < 0f) travel = 0f
                        travel += consumed.y
                        if (kotlin.math.abs(travel) >= threshold) {
                            collapsed = travel < 0f
                            travel = 0f
                        }
                    }
                    return Offset.Zero
                }
            }
        }
        if (current !is Page.Play) Row {
            if (wide) {
                PermanentDrawerSheet(Modifier.width(214.dp), windowInsets = WindowInsets.safeDrawing.only(WindowInsetsSides.Top)) {
                    Text("Cinlum", Modifier.padding(24.dp), style = MaterialTheme.typography.headlineMedium)
                    Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
                        Tab.entries.forEach { tab ->
                            NavigationDrawerItem(shape = cardShape,
                                label = { Text(tab.title) }, icon = { Icon(tab.icon, null) },
                                selected = model.tab == tab, onClick = { select(tab) },
                                modifier = Modifier.padding(horizontal = 10.dp)
                            )
                        }
                    }
                    TextButton(onClick = { open(Page.Profiles) }, modifier = Modifier.padding(12.dp)) {
                        Icon(Icons.Default.Person, null)
                        Spacer(Modifier.width(8.dp))
                        Text(state.profile.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            Column(Modifier.weight(1f).fillMaxHeight()) {
                if (current !is Page.Details) Row(Modifier.fillMaxWidth().padding(horizontal = inset, vertical = 6.dp)
                    .heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (current is Page.Connect && current.account == null) {
                        TextButton(onClick = back) { Text("Close") }
                    } else {
                        if (current != null) {
                            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                        }
                        if (current == null && model.tab == Tab.HOME && state.servers.isNotEmpty()) {
                            Image(painterResource(R.drawable.cinlum_mark), null, Modifier.size(32.dp))
                            Spacer(Modifier.width(10.dp))
                        }
                        Text(current?.title ?: model.tab.title, Modifier.weight(1f),
                            style = MaterialTheme.typography.headlineMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    if (current == null && model.tab in listOf(Tab.HOME, Tab.LIBRARIES)) {
                        if (state.servers.isNotEmpty()) {
                            IconButton({ model.reload() }, enabled = !model.refreshing) {
                                Icon(Icons.Default.Refresh, "Refresh")
                            }
                        }
                        if (model.tab == Tab.LIBRARIES) {
                            IconButton({ open(Page.Connect()) }) { Icon(Icons.Default.Add, "Add server") }
                        }
                    }
                }
                model.saveError?.let { Text(it, Modifier.padding(horizontal = inset), color = MaterialTheme.colorScheme.error) }
                if (model.refreshing || model.saving) LinearProgressIndicator(Modifier.fillMaxWidth())
                model.error?.let { Failure(it) { model.reload() } }
                Box(Modifier.weight(1f).padding(horizontal = if (current is Page.Details) 0.dp else inset)
                    .fillMaxWidth().nestedScroll(scroll)) {
                    saved.SaveableStateProvider(if (current == null) model.tab.name else nav.size) {
                        CompositionLocalProvider(LocalMediaActions provides cardActions,
                            LocalVideoInset provides if (scrollUnderVideo) videoInset else 0.dp) {
                            when (current) {
                                Page.Discover -> {
                                    val rows = state.hubs.filterNot { it.homeShelf }
                                    LazyColumn(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                                        if (rows.isEmpty()) item { Caption("No recommendations available.") }
                                        items(rows) { Shelf(it.title, it.items, open) }
                                    }
                                }
                                Page.Customize -> CustomizeHome(model, state)
                                Page.Music -> {
                                    if (model.music.current == null) LaunchedEffect(Unit) { pop() }
                                    else NowPlaying(model.music)
                                }
                                Page.Downloads -> Downloads(model, open)
                                Page.Live -> LiveTV(model, open)
                                Page.Explore -> Explore(model, open)
                                Page.Party -> Party(model, open)
                                Page.Services -> Services(model)
                                Page.Playlists -> Load({ model.engine.getPlaylists() }) { rows ->
                                    MediaList(rows, open)
                                }
                                is Page.Tools -> ItemTools(model, current.item, open)
                                is Page.Person -> PersonPage(model, current, open)
                                is Page.CatalogItemPage -> CatalogPage(model, current.seed, open)
                                is Page.CollectionList -> Load({
                                    model.engine.getCollections(current.section.serverId, current.section.id)
                                }) { MediaList(it, open) }
                                is Page.Library -> Library(model.engine, current, open)
                                is Page.Details -> key(current.serverId, current.itemId) {
                                    BoxWithConstraints(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                                        Details(model.engine, current, inset, maxHeight,
                                            maxWidth < 600.dp && maxHeight > maxWidth, open)
                                    }
                                }
                                is Page.Connect -> Connect(model, current)
                                is Page.Controls -> Controls(model.engine, current.server)
                                Page.Profiles -> Profiles(model, state)
                                Page.Servers -> Servers(model, state, open)
                                null -> when (model.tab) {
                                    Tab.HOME, Tab.LIBRARIES -> Catalog(
                                        state.visibleCatalog(model.settings), model.settings, model.tab, model.refreshing, compact, open)
                                    Tab.WATCHLIST -> Watchlist(model, open)
                                    Tab.SEARCH -> Search(model, state, open)
                                    Tab.SETTINGS -> Settings(model, state, open)
                                }
                                is Page.Play -> Unit
                            }
                        }
                    }
                    if (current is Page.Details) {
                        FilledIconButton(onClick = back, modifier = Modifier.statusBarsPadding().padding(12.dp),
                            colors = IconButtonDefaults.filledIconButtonColors(
                                containerColor = Color.Black.copy(alpha = 0.6f), contentColor = Color.White
                            )) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
                    }
                }
                if (!scrollUnderVideo) Spacer(Modifier.height(videoInset))
                MiniPlayer(model.music) { if (current != Page.Music) open(Page.Music) }
                if (showTabs) {
                    PhoneTabs(model.tab, compact, barFraction < 1f, { collapsed = false }, select,
                        Modifier.padding(start = tabStart).width(tabWidth).height(tabHeight))
                }
            }
        }
        // Keep a single player composition while changing its bounds. Moving it
        // between two navigation destinations would release ExoPlayer.
        if (video != null) key(video) {
            LaunchedEffect(video) {
                if (!mini) model.minimizedVideo = null
                model.music.stop()
            }
            // The system PiP window already provides the thumbnail bounds.
            val bounds = if (mini && !inPiP) Modifier.align(Alignment.BottomEnd)
                .padding(end = 12.dp, bottom = miniBottom)
                .width(thumbnailWidth).height(thumbnailHeight).clip(cardShape) else Modifier.fillMaxSize()
            Box(bounds.background(Color.Black)) {
                Playback(model, video, mini, inPiP, back = {
                    if (mini) {
                        model.minimizedVideo = null
                        model.reload()
                    } else back()
                }, resize = {
                    if (mini) {
                        nav.add(video)
                        model.minimizedVideo = null
                    } else if (nav.lastOrNull() === video) {
                        model.minimizedVideo = video
                        pop()
                    }
                })
            }
        }
    }
}

@Composable
private fun PhoneTabs(selected: Tab, compact: Boolean, collapsed: Boolean, expand: () -> Unit,
                      select: (Tab) -> Unit, modifier: Modifier) {
    val colors = MaterialTheme.colorScheme
    val glass = Brush.verticalGradient(listOf(
        colors.surfaceContainerHigh.copy(alpha = 0.96f),
        colors.surface.copy(alpha = 0.86f)
    ))
    Row(modifier.padding(vertical = 4.dp)
        .shadow(8.dp, CircleShape).background(glass, CircleShape)
        .border(1.dp, colors.onSurface.copy(alpha = 0.11f), CircleShape)
        .padding(4.dp).selectableGroup(), verticalAlignment = Alignment.CenterVertically) {
        if (collapsed) {
            IconButton(expand, Modifier.fillMaxSize()) {
                Icon(selected.icon, "Expand tabs, ${selected.title} selected", tint = colors.primary)
            }
            return@Row
        }
        Tab.entries.forEach { tab ->
            val active = selected == tab
            val tint = if (active) colors.primary else colors.onSurfaceVariant
            val cell = Modifier.weight(1f).clip(CircleShape)
                .background(if (active) colors.primary.copy(alpha = 0.14f) else Color.Transparent)
                .selectable(active, role = Role.Tab) { select(tab) }
            val label: @Composable () -> Unit = {
                Icon(tab.icon, null, Modifier.size(20.dp), tint = tint)
                Text(tab.title, style = MaterialTheme.typography.labelMedium, color = tint,
                    textAlign = TextAlign.Center, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (compact) {
                Row(cell.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(7.dp, Alignment.CenterHorizontally)) { label() }
            } else {
                Column(cell.heightIn(min = 52.dp), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically)) { label() }
            }
        }
    }
}

@Composable
private fun Catalog(state: LibraryState, settings: AppSettings?, tab: Tab, refreshing: Boolean,
                    compact: Boolean, open: (Page) -> Unit) {
    if (tab == Tab.HOME && state.servers.isEmpty()) {
        LazyColumn(Modifier.fillMaxSize(), verticalArrangement = Arrangement.Center,
            contentPadding = PaddingValues(bottom = LocalVideoInset.current),
            horizontalAlignment = Alignment.CenterHorizontally) {
            item {
                Image(painterResource(R.drawable.cinlum_mark), null, Modifier.size(if (compact) 56.dp else 120.dp))
                Text("Welcome to Cinlum", style = MaterialTheme.typography.headlineMedium)
                Text("Connect Plex, Jellyfin, or Emby to start watching your library.",
                    Modifier.widthIn(max = if (compact) 480.dp else 340.dp).padding(vertical = if (compact) 8.dp else 16.dp),
                    style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center,
                    color = MaterialTheme.colorScheme.onSurfaceVariant)
                PrimaryAction("Add server", icon = Icons.Default.Add) { open(Page.Connect()) }
            }
        }
        return
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(18.dp),
        contentPadding = PaddingValues(bottom = 20.dp + LocalVideoInset.current)) {
        if (state.unavailable.isNotEmpty()) item {
            Caption("Couldn't refresh " + state.unavailable.joinToString())
        }
        if (tab == Tab.LIBRARIES || state.hubs.isEmpty()) {
            items(state.libraries, key = { it.layoutId }) { lib ->
                Entry(lib.title, listOfNotNull(lib.serverName, lib.itemCount?.let { "$it items" }).joinToString(" · "),
                    libraryIcon(lib.kind)) { open(Page.Library(lib)) }
            }
            if (state.servers.isEmpty()) item {
                Entry("Add server", "Connect Plex, Jellyfin, or Emby to browse your libraries.", ServersIcon) {
                    open(Page.Connect())
                }
            } else if (!refreshing && state.libraries.isEmpty()) item { Caption("No libraries available.") }
            if (tab == Tab.LIBRARIES) libraryShortcuts(settings, open)
        } else {
            if ("featured" !in settings?.hiddenHomeSections.orEmpty()) {
                item(key = "home.featured") { HomeSpotlight(state.hubs, open) }
            }
            items(state.hubs, key = { it.id }) { hub ->
                val library = state.libraries.find { "recent_library:" + it.serverId + ":" + it.id == hub.hubKey }
                Shelf(library?.title ?: hub.title, hub.items, open,
                    library?.let { "Recently added · " + it.serverName })
            }
        }
    }
}
