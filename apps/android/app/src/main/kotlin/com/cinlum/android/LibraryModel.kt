package com.cinlum.android

import android.app.Application
import androidx.compose.runtime.*
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.merge
import uniffi.cinlum_core.*

// UniFFI polls native futures on the calling thread, including synchronous SQLite work.
internal suspend fun <T> nativeCall(block: suspend () -> T): T = withContext(Dispatchers.IO) { block() }

data class LibraryState(
    val profile: UserProfile,
    val profiles: List<UserProfile>,
    val servers: List<ServerConnection>,
    val links: List<LinkedPlexAccount>,
    val libraries: List<LibrarySection> = emptyList(),
    val hubs: List<Hub> = emptyList(),
    val unavailable: List<String> = emptyList()
)

val ServerConnection.hasControls get() = serverType == ServerType.PLEX && isOwned

fun Exception.userMessage() = when (this) {
    is CinlumException.Auth -> "Sign-in failed. Check your username, password or PIN."
    is CinlumException.Network -> "Can't reach the server. Check the address and connection."
    is CinlumException.InvalidInput -> "Check your details and try again."
    else -> "Couldn't complete this request. Please try again."
}

internal class VideoNavigation(private val pages: MutableList<Page>) {
    var minimized by mutableStateOf<Page.Play?>(null)
    val current get() = pages.lastOrNull() as? Page.Play ?: minimized

    fun stop() {
        minimized = null
        if (pages.lastOrNull() is Page.Play) pages.removeAt(pages.lastIndex)
    }
}

class LibraryModel(app: Application) : AndroidViewModel(app) {
    private val playbackPreferences = app.getSharedPreferences("playback", Application.MODE_PRIVATE)
    var automaticPiP by mutableStateOf(playbackPreferences.getBoolean("automaticPiP", true))
        private set

    fun chooseAutomaticPiP(enabled: Boolean) {
        automaticPiP = enabled
        playbackPreferences.edit().putBoolean("automaticPiP", enabled).apply()
    }

    var pendingLink by mutableStateOf<String?>(null)
    fun acceptLink(intent: android.content.Intent) {
        if (intent.action == android.content.Intent.ACTION_VIEW && intent.data?.scheme == "cinlum")
            pendingLink = intent.dataString
    }

    var pairingCode by mutableStateOf<String?>(null)
    val navigation = mutableStateListOf<Page>()
    internal val video = VideoNavigation(navigation)
    var tab by mutableStateOf(Tab.HOME)
    var settings by mutableStateOf<AppSettings?>(null)
        private set
    val theme get() = settings?.themeMode ?: ThemeMode.SYSTEM

    internal fun saveTrack(key: String, type: Int, value: String) {
        if (settings?.rememberTracksPerTitle != true) return
        try {
            val old = engine.getScopedTrackPref(key) ?: ScopedTrackPref(key, null, null, 0, 0)
            engine.saveScopedTrackPref(if (type == androidx.media3.common.C.TRACK_TYPE_AUDIO)
                old.copy(audioStreamId = value) else old.copy(subtitleStreamId = value))
        } catch (_: CinlumException) { saveError = "Couldn’t save the track selection." }
    }

    fun chooseTheme(mode: ThemeMode) {
        if (theme != mode) updateSettings { copy(themeMode = mode) }
    }

    fun importSettings(json: String) {
        if (saving) return
        saving = true
        saveError = null
        viewModelScope.launch {
            try { settings = nativeCall { engine.importSettingsJson(json) } }
            catch (e: CinlumException) { saveError = "Couldn’t import settings. Check the JSON." }
            finally { saving = false }
        }
    }

    fun updateSettings(edit: AppSettings.() -> AppSettings) {
        if (saving) return
        saving = true
        saveError = null
        viewModelScope.launch {
            try {
                settings = withContext(Dispatchers.IO) {
                    val updated = engine.getSettings().edit()
                    engine.saveSettings(updated)
                    updated
                }
            } catch (e: CinlumException) {
                saveError = e.userMessage()
            } finally {
                saving = false
            }
        }
    }

    val engine get() = getApplication<CinlumApplication>().engine
    var library by mutableStateOf<LibraryState?>(null)
        private set
    var refreshing by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    private var refresh: Job? = null

    internal val music get() = getApplication<CinlumApplication>().music
    internal val progress get() = getApplication<CinlumApplication>().progress

    init {
        // Home can finish before a player's final Stop or a reconnect replay reaches the server.
        viewModelScope.launch {
            progress.refreshAfterHistoryChange({ library?.profile?.id }) { reload() }
        }
        reload()
    }

    // Keep a submitted change alive through rotation and block concurrent edits.
    var saving by mutableStateOf(false)
        private set
    var saveError by mutableStateOf<String?>(null)

    private val watchedChanges = mutableStateMapOf<Pair<String, String>, Boolean>()
    fun watched(item: MediaItem) = watchedChanges[item.serverId to item.id] ?: item.isWatched

    private val favorites = mutableStateMapOf<Pair<String, String>, Boolean>()
    fun favorite(item: MediaItem) = favorites[item.serverId to item.id] ?: item.isFavorite

    fun playbackStarted(item: MediaItem) {
        watchedChanges.remove(item.serverId to item.id)
    }

    fun markWatched(item: MediaItem, watched: Boolean) = editItem(item, watched = watched) { owner ->
        engine.setWatchedForOwner(owner, item.id, watched)
    }

    fun setFavorite(item: MediaItem, favorite: Boolean) = editItem(item, favorite) { owner ->
        engine.setFavoriteForOwner(owner, item.id, favorite)
    }

    fun addToWatchlist(item: MediaItem, key: String) = editItem(item) { owner ->
        engine.toggleWatchlistForProfile(owner.profileId, key, true)
    }

    // Keep the current search, library page and scroll position across an edit.
    private fun editItem(item: MediaItem, favorite: Boolean? = null, watched: Boolean? = null,
                         write: suspend (ProgressOwner) -> Unit) {
        if (saving) return
        val state = library ?: return
        val server = state.servers.firstOrNull { it.id == item.serverId && it.profileId == state.profile.id }
        if (server == null) {
            saveError = "This server is no longer available."
            return
        }
        saving = true
        saveError = null
        viewModelScope.launch {
            try {
                try {
                    nativeCall { write(engine.mediaActionOwner(server)) }
                } catch (e: CinlumException.WatchedChangeAccepted) {
                    saveError = e.reason
                }
                if (watched != null) watchedChanges[item.serverId to item.id] = watched
                if (favorite != null) favorites[item.serverId to item.id] = favorite
                reload()
            } catch (e: Exception) {
                ensureActive()
                saveError = e.userMessage()
            } finally {
                saving = false
            }
        }
    }

    fun change(action: suspend CinlumEngine.() -> Unit) {
        if (saving) return
        saving = true
        saveError = null
        viewModelScope.launch {
            try {
                music.stop()
                withContext(Dispatchers.IO) { engine.action() }
                navigation.clear()
                reload(reset = true)
            } catch (e: Exception) {
                ensureActive()
                saveError = e.userMessage()
            } finally {
                saving = false
            }
        }
    }

    // One refresh owns the visible profile. Late responses from a previous
    // profile or Plex member must never repopulate its successor's Home.
    fun reload(reset: Boolean = false) {
        refresh?.cancel()
        if (reset) {
            video.minimized = null
            watchedChanges.clear()
            favorites.clear()
            library = null
        }
        error = null
        refreshing = true
        refresh = viewModelScope.launch {
            try {
                if (library == null) settings = withContext(Dispatchers.IO) { engine.getSettings() }
                val state = withContext(Dispatchers.IO) {
                    LibraryState(engine.activeProfile(), engine.listProfiles(),
                        engine.listServers(), engine.linkedPlexAccounts())
                }
                // Also recover on startup, account changes and manual refresh after a provider outage.
                if (state.servers.isNotEmpty()) getApplication<CinlumApplication>().recovery.request()
                val homes = withContext(Dispatchers.IO) {
                    engine.getCachedHome().associateBy { it.server.id }.toMutableMap()
                }
                val failed = mutableSetOf<String>()
                suspend fun publish() {
                    library = withContext(Dispatchers.Default) {
                        val ordered = state.servers.mapNotNull { homes[it.id] }
                        state.copy(
                            libraries = ordered.flatMap { it.libraries },
                            hubs = engine.mergeHomeHubs(ordered.flatMap { it.hubs }).filter { it.items.isNotEmpty() },
                            unavailable = state.servers.filter {
                                it.id in failed || homes[it.id]?.error != null
                            }.map { it.name }
                        )
                    }
                }
                publish()
                // Fetch in parallel, then apply results serially in the user's server order.
                state.servers.map { server ->
                    flow {
                        val home = try {
                            nativeCall { engine.getServerHome(server.id) }
                        } catch (e: CinlumException) {
                            null
                        }
                        emit(server.id to home)
                    }
                }.merge().collect { (id, home) ->
                    if (home == null) failed.add(id) else homes[id] = home
                    publish()
                }
            } catch (e: Exception) {
                ensureActive()
                error = e.userMessage()
            } finally {
                if (isActive) refreshing = false
            }
        }
    }
}
