package com.cinlum.android

import android.app.Application
import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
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
    internal val progress = ProgressWriter(CoroutineScope(Dispatchers.IO)) { update ->
        engine.reportPlaybackProgress(update.owner, update.itemId, update.position, update.duration, update.status)
    }
}
