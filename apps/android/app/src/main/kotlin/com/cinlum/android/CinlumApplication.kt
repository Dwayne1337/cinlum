package com.cinlum.android

import android.app.Application
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.cinlum_core.CinlumEngine
import uniffi.cinlum_core.CinlumException
import uniffi.cinlum_core.PlaybackSessionInfo
import uniffi.cinlum_core.ProgressOwner

internal data class ProgressUpdate(
    val owner: ProgressOwner,
    val itemId: String,
    val position: Long,
    val duration: Long,
    val status: String
)

internal class ProgressWriter<Report : AutoCloseable>(
    scope: CoroutineScope,
    stage: (ProgressUpdate) -> Report,
    deliver: suspend (Report) -> Unit
) {
    private class Entry<Report>(var update: ProgressUpdate) {
        var needsStage = true
        var stored: ProgressUpdate? = null
        var report: Report? = null
    }

    // Enqueue synchronously on the player thread, before any dispatcher can reorder callbacks.
    private val pending = ArrayDeque<Entry<Report>>()
    private val submissions = Channel<Unit>(Channel.CONFLATED)
    private val staged = Channel<Unit>(Channel.CONFLATED)
    private var inFlight: ProgressUpdate? = null
    private val loading = mutableSetOf<ResumePositions>()
    private val historyChanges = MutableSharedFlow<String>()

    init {
        scope.launch {
            try {
                coroutineScope {
                    // A replay or a slow provider can block delivery, never the next SQLite write.
                    launch { stageSubmissions(stage) }
                    deliverInOrder(deliver)
                }
            } finally {
                val remaining = synchronized(pending) {
                    pending.mapNotNull { it.report }
                }
                remaining.forEach { it.close() }
            }
        }
    }

    private suspend fun stageSubmissions(stage: (ProgressUpdate) -> Report) {
        for (signal in submissions) {
            while (currentCoroutineContext().isActive) {
                val (entry, update) = synchronized(pending) {
                    pending.firstOrNull { it.needsStage }?.let { it to it.update }
                } ?: break
                val report = try { stage(update) } catch (_: CinlumException) { null }
                // Keep the previous checkpoint live until its replacement is
                // durable. An earlier Pause or Stop may be delivered meanwhile.
                val retired = synchronized(pending) {
                    entry.needsStage = entry.update !== update
                    if (report != null) {
                        val old = entry.report
                        entry.report = report
                        entry.stored = update
                        old
                    } else {
                        if (!entry.needsStage) {
                            val stored = entry.stored
                            if (stored == null) pending.remove(entry) else entry.update = stored
                        }
                        null
                    }
                }
                retired?.close()
                staged.trySend(Unit)
            }
        }
    }

    private suspend fun deliverInOrder(deliver: suspend (Report) -> Unit) {
        for (signal in staged) {
            while (currentCoroutineContext().isActive) {
                val entry = synchronized(pending) {
                    pending.firstOrNull()?.takeUnless { it.needsStage }?.also {
                        pending.removeFirst()
                        inFlight = it.update
                    }
                } ?: break
                try {
                    checkNotNull(entry.report).use { deliver(it) }
                    if (entry.update.status == "stopped") historyChanged(entry.update.owner.profileId)
                } catch (_: CinlumException) {
                    // One rejected report must not prevent a later stop or a new session.
                } finally {
                    synchronized(pending) { inFlight = null }
                }
            }
        }
    }

    suspend fun historyChanged(profileId: String) {
        historyChanges.emit(profileId)
    }

    suspend fun refreshAfterHistoryChange(visibleProfile: () -> String?, reload: () -> Unit) {
        historyChanges.collect { profileId ->
            if (profileId == visibleProfile()) reload()
        }
    }

    fun submit(update: ProgressUpdate) {
        synchronized(pending) {
            if (update.status == "playing") {
                // Pause and stop are boundaries, even when the same item resumes.
                val previous = pending.indexOfLast {
                    it.update.owner == update.owner && it.update.itemId == update.itemId
                }
                if (previous >= 0 && pending[previous].update.status == "playing") {
                    val entry = pending.removeAt(previous)
                    entry.update = update
                    entry.needsStage = true
                    pending.addLast(entry)
                } else {
                    pending.addLast(Entry(update))
                }
            } else {
                pending.addLast(Entry(update))
            }
            loading.forEach { it.record(update) }
        }
        submissions.trySend(Unit).getOrThrow()
    }

    // The owner is known only after fetching the session. Remember writes
    // overlapping that fetch even if they finish before the response arrives.
    private class ResumePositions(val itemId: String) {
        val positions = mutableMapOf<ProgressOwner, Long>()

        fun record(update: ProgressUpdate) {
            if (update.itemId != itemId || update.status == "started" || update.duration <= 0) return
            // An ended item should replay from the beginning.
            positions[update.owner] = if (update.position >= update.duration) 0 else update.position
        }
    }

    suspend fun startSession(itemId: String, load: suspend () -> PlaybackSessionInfo): PlaybackSessionInfo {
        val resume = ResumePositions(itemId)
        synchronized(pending) {
            inFlight?.let(resume::record)
            pending.forEach { resume.record(it.update) }
            loading.add(resume)
        }
        val session = try {
            load()
        } finally {
            synchronized(pending) { loading.remove(resume) }
        }
        val position = resume.positions[session.progressOwner] ?: return session
        return session.copy(resumePositionMs = position)
    }
}

internal class WatchHistoryRecovery(
    scope: CoroutineScope,
    activeProfile: () -> String,
    onRecovered: suspend (String) -> Unit,
    sync: suspend (String) -> Int
) {
    // Keep at most one follow-up when refresh, sign-in or reconnect occurs during a replay.
    private val requests = Channel<Unit>(Channel.CONFLATED)

    init {
        scope.launch {
            for (request in requests) {
                try {
                    // A profile switch during delivery must not credit the newly active profile.
                    val profileId = activeProfile()
                    if (sync(profileId) > 0) onRecovered(profileId)
                } catch (_: CinlumException) {
                    // Pending rows stay in core for the next recovery attempt.
                }
            }
        }
    }

    fun request() {
        requests.trySend(Unit)
    }

    // These callbacks run serially on Android's connectivity thread. A local
    // media server can already be reachable before public internet validation.
    private var validated: Boolean? = null

    fun networkAvailable() {
        validated = null
        request()
    }

    fun validationChanged(online: Boolean) {
        if (validated == false && online) request()
        validated = online
    }
}

class CinlumApplication : Application() {
    companion object {
        @JvmStatic private external fun initTls(context: Context)
    }

    internal val music by lazy { MusicQueue(this) }

    val engine by lazy {
        System.loadLibrary("cinlum_core")
        initTls(this)
        CinlumEngine(noBackupFilesDir.absolutePath)
    }

    // Share the engine's lifetime so leaving the player cannot cancel its queued stop.
    private val historyScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    internal val progress = ProgressWriter(historyScope, stage = { update ->
        engine.stagePlaybackReport(update.owner, update.itemId, update.position, update.duration, update.status)
    }, deliver = { report -> engine.deliverPlaybackReport(report) })

    internal val recovery = WatchHistoryRecovery(
        historyScope,
        activeProfile = { engine.activeProfile().id },
        onRecovered = progress::historyChanged,
        sync = { engine.syncOfflineWatchStatesForProfile(it) }
    )

    override fun onCreate() {
        super.onCreate()
        val connectivity = getSystemService(ConnectivityManager::class.java) ?: return
        // One callback for the process, independent of activity or player recreation.
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) = recovery.networkAvailable()

            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                recovery.validationChanged(capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED))
            }
        }
        try {
            connectivity.registerDefaultNetworkCallback(callback)
        } catch (_: RuntimeException) {
            // Android can reject registration at its per-UID limit. Library refresh still retries.
        }
    }
}
