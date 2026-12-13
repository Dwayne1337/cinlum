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
import kotlinx.coroutines.launch
import uniffi.cinlum_core.CinlumEngine
import uniffi.cinlum_core.CinlumException
import uniffi.cinlum_core.ProgressOwner

internal data class ProgressUpdate(
    val owner: ProgressOwner,
    val itemId: String,
    val position: Long,
    val duration: Long,
    val status: String
)

internal class ProgressWriter(scope: CoroutineScope, write: suspend (ProgressUpdate) -> Unit) {
    // Enqueue synchronously on the player thread, before any dispatcher can reorder callbacks.
    private val pending = ArrayDeque<ProgressUpdate>()
    private val wake = Channel<Unit>(Channel.CONFLATED)

    init {
        scope.launch {
            for (signal in wake) {
                while (true) {
                    val update = synchronized(pending) { pending.removeFirstOrNull() } ?: break
                    try {
                        write(update)
                    } catch (_: CinlumException) {
                        // One rejected report must not prevent a later stop or a new session.
                    }
                }
            }
        }
    }

    fun submit(update: ProgressUpdate) {
        synchronized(pending) {
            if (update.status == "playing") {
                // Pause and stop are boundaries, even when the same item resumes.
                val previous = pending.indexOfLast { it.owner == update.owner && it.itemId == update.itemId }
                if (previous >= 0 && pending[previous].status == "playing") pending.removeAt(previous)
            }
            pending.addLast(update)
        }
        wake.trySend(Unit).getOrThrow()
    }
}

internal class WatchHistoryRecovery(scope: CoroutineScope, sync: suspend () -> Unit) {
    // Keep at most one follow-up when refresh, sign-in or reconnect occurs during a replay.
    private val requests = Channel<Unit>(Channel.CONFLATED)

    init {
        scope.launch {
            for (request in requests) {
                try {
                    sync()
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

    val engine by lazy {
        System.loadLibrary("cinlum_core")
        initTls(this)
        CinlumEngine(noBackupFilesDir.absolutePath)
    }

    // Share the engine's lifetime so leaving the player cannot cancel its queued stop.
    private val historyScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    internal val progress = ProgressWriter(historyScope) { update ->
        engine.reportPlaybackProgress(update.owner, update.itemId, update.position, update.duration, update.status)
    }

    internal val recovery = WatchHistoryRecovery(historyScope) {
        // Core resolves the active profile and matches each row to its original provider account.
        engine.syncOfflineWatchStates()
    }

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
