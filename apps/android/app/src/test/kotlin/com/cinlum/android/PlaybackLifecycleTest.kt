package com.cinlum.android

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.media3.common.Player
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test
import uniffi.cinlum_core.CinlumException
import uniffi.cinlum_core.PlaybackSessionInfo
import uniffi.cinlum_core.ProgressOwner

class PlaybackLifecycleTest {
    @Test fun pictureInPictureRequiresActiveVideoAndAnOpenPlayer() {
        assertTrue(canEnterPictureInPicture(playing = true, videoSelected = true, finishing = false))
        assertFalse(canEnterPictureInPicture(playing = false, videoSelected = true, finishing = false))
        assertFalse(canEnterPictureInPicture(playing = true, videoSelected = false, finishing = false))
        assertFalse(canEnterPictureInPicture(playing = true, videoSelected = true, finishing = true))
    }

    @Test fun screenSleepsOnPauseAndEndAndWakesOnReplay() {
        var awake = false
        val screen = PlaybackScreenAwake { awake = it }
        screen.onPlaybackStateChanged(Player.STATE_READY)
        assertFalse(awake)
        screen.onIsPlayingChanged(true)
        assertTrue(awake)
        screen.onIsPlayingChanged(false)
        assertFalse(awake)
        screen.onIsPlayingChanged(true)
        assertTrue(awake)
        screen.onPlaybackStateChanged(Player.STATE_ENDED)
        assertFalse(awake)
        screen.onIsPlayingChanged(true)
        assertTrue(awake)
        screen.onPlaybackStateChanged(Player.STATE_IDLE)
        assertFalse(awake)
    }

    private class Fixture : LifecycleOwner {
        override val lifecycle = LifecycleRegistry.createUnsafe(this)
        val prepared = mutableListOf<Pair<String, Long>>()
        var playWhenReady = false

        fun sessionReady(fallback: String? = null) =
            PlaybackSources("direct", 700L, fallback,
                prepare = { url, position -> prepared.add(url to position) },
                play = { playWhenReady = true },
                pause = { playWhenReady = false }
            ).also { lifecycle.addObserver(it) }
    }

    @Test fun sessionCompletingAfterStopWaitsForStartAndOnlyAutoplaysOnce() {
        val activity = Fixture()
        activity.lifecycle.currentState = Lifecycle.State.STARTED
        activity.lifecycle.currentState = Lifecycle.State.CREATED
        activity.sessionReady()
        assertTrue(activity.prepared.isEmpty())
        assertFalse(activity.playWhenReady)

        activity.lifecycle.currentState = Lifecycle.State.STARTED
        assertTrue(activity.playWhenReady)
        activity.lifecycle.currentState = Lifecycle.State.CREATED
        assertFalse(activity.playWhenReady)
        activity.lifecycle.currentState = Lifecycle.State.STARTED
        assertFalse(activity.playWhenReady)
        assertEquals(listOf("direct" to 700L), activity.prepared)
    }

    @Test fun recoveryPreservesUserPauseLifecyclePauseAndPlayingIntent() {
        for (pause in listOf("user", "stop", "none")) {
            val activity = Fixture()
            activity.lifecycle.currentState = Lifecycle.State.STARTED
            val session = activity.sessionReady("hls")
            assertTrue(activity.playWhenReady)
            when (pause) {
                "user" -> activity.playWhenReady = false
                "stop" -> activity.lifecycle.currentState = Lifecycle.State.CREATED
            }
            assertTrue(session.recover(950L))
            assertEquals(pause == "none", activity.playWhenReady)
            assertFalse(session.recover(1000L))
            assertEquals(listOf("direct" to 700L, "hls" to 950L), activity.prepared)
        }
    }

    @Test fun reportsStayWithTheirStartingAccountAndSkipOwnerlessSessions() {
        val reports = mutableListOf<Pair<ProgressOwner, String>>()
        fun listener(owner: ProgressOwner?) = PlaybackProgress(owner, "movie", { 1L }, { 10L }) {
            reports.add(it.owner to it.status)
        }
        val original = ProgressOwner("profile", "server", "first")
        val first = listener(original)
        first.onIsPlayingChanged(true)
        val replacement = original.copy(account = "second")
        val second = listener(replacement)
        second.onIsPlayingChanged(true)
        second.tick()
        first.stop()
        val unowned = listener(null)
        unowned.onIsPlayingChanged(true)
        unowned.tick()
        unowned.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        unowned.stop()
        assertEquals(listOf(original to "started", replacement to "started",
            replacement to "playing", original to "stopped"), reports)
    }

    @Test fun startWaitsForPlaybackButNotDurationAndDoesNotRepeatOnResumeOrBuffering() {
        val owner = ProgressOwner("profile", "server", "viewer")
        val reports = mutableListOf<ProgressUpdate>()
        var duration = -1L
        val player = PlaybackProgress(owner, "track", { 400L }, { duration }, reports::add)
        player.onPlaybackStateChanged(Player.STATE_READY)
        player.onPlayWhenReadyChanged(true, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        player.onIsPlayingChanged(false)
        assertTrue(reports.isEmpty())
        player.onIsPlayingChanged(true)
        assertEquals(listOf(ProgressUpdate(owner, "track", 400L, 0L, "started")), reports)
        duration = 10_000L
        player.onIsPlayingChanged(false)
        player.onIsPlayingChanged(true)
        player.onIsPlayingChanged(false)
        player.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        player.onIsPlayingChanged(true)
        player.tick()
        player.stop()
        assertEquals(listOf("started", "paused", "playing", "stopped"), reports.map { it.status })
    }

    @Test fun unknownDurationStillEndsTheSessionExactlyOnce() {
        val owner = ProgressOwner("profile", "server", "viewer")
        val reports = mutableListOf<ProgressUpdate>()
        val player = PlaybackProgress(owner, "track", { 400L }, { -1L }, reports::add)
        player.onIsPlayingChanged(true)
        player.tick()
        player.onPlaybackStateChanged(Player.STATE_ENDED)
        player.stop()
        assertEquals(listOf("started", "stopped"), reports.map { it.status })
        assertEquals(ProgressUpdate(owner, "track", 400L, 0L, "stopped"), reports.last())
    }

    private class TestReport(val update: ProgressUpdate) : AutoCloseable {
        var closes = 0
        override fun close() { closes++ }
    }

    private fun progressWriter(scope: CoroutineScope, write: suspend (ProgressUpdate) -> Unit) =
        ProgressWriter(scope, ::TestReport) { write(it.update) }

    @Test fun reportsAreReleasedAfterDeliveryFailureReplacementAndCancellation() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val blocked = CompletableDeferred<Unit>()
        val reports = mutableListOf<TestReport>()
        val delivered = mutableListOf<String>()
        val writer = ProgressWriter(scope, stage = { update ->
            if (update.itemId == "rejected") throw CinlumException.InvalidInput("fixture")
            TestReport(update).also(reports::add)
        }) { report ->
            delivered.add(report.update.status)
            when (report.update.status) {
                "started" -> throw CinlumException.Network("fixture")
                "paused" -> blocked.await()
            }
        }
        val tick = ProgressUpdate(ProgressOwner("profile", "server", "account"), "movie", 10L, 100L, "playing")
        try {
            writer.submit(tick.copy(itemId = "rejected"))
            writer.submit(tick.copy(status = "started", duration = 0))
            writer.submit(tick.copy(status = "paused"))
            writer.submit(tick)
            writer.submit(tick.copy(position = 20))
            writer.submit(tick.copy(status = "stopped", duration = 0))
            assertEquals(listOf("started", "paused"), delivered)
            assertEquals(listOf(1, 0, 1, 0, 0), reports.map { it.closes })
        } finally {
            scope.cancel()
        }
        assertEquals(listOf(1, 1, 1, 1, 1), reports.map { it.closes })
    }

    @Test fun pauseAndFinalStopWaitForEarlierProgress() = runBlocking {
        val dispatcher = Dispatchers.IO.limitedParallelism(1)
        val scope = CoroutineScope(dispatcher)
        val caller = Thread.currentThread()
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val finished = CompletableDeferred<Unit>()
        val original = ProgressOwner("profile", "server", "first")
        val replacement = original.copy(account = "second")
        val writes = mutableListOf<ProgressUpdate>()
        val writer = progressWriter(scope) { update ->
            assertNotSame(caller, Thread.currentThread())
            if (update.status == "started") {
                started.complete(Unit)
                release.await()
            }
            writes.add(update)
            if (update.status == "paused") throw CinlumException.Network("fixture")
            if (update.owner == replacement) finished.complete(Unit)
        }
        try {
            withTimeout(5_000) {
                var position = 1_000L
                val player = PlaybackProgress(original, "movie", { position }, { 8_000L }, writer::submit)
                player.onIsPlayingChanged(true)
                player.tick()
                started.await()
                position = 2_000L
                player.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
                position = 8_000L
                player.onPlaybackStateChanged(Player.STATE_ENDED)
                player.stop() // disposal must not enqueue a second stop
                val next = ProgressUpdate(replacement, "movie", 500L, 8_000L, "stopped")
                writer.submit(next)
                // Let any independently launched writes run while the first is suspended.
                withContext(dispatcher) { assertTrue(writes.isEmpty()) }
                release.complete(Unit)
                finished.await()
                assertEquals(listOf(
                    ProgressUpdate(original, "movie", 1_000L, 8_000L, "started"),
                    ProgressUpdate(original, "movie", 1_000L, 8_000L, "playing"),
                    ProgressUpdate(original, "movie", 2_000L, 8_000L, "paused"),
                    ProgressUpdate(original, "movie", 8_000L, 8_000L, "stopped"),
                    next
                ), writes)
            }
        } finally {
            scope.cancel()
        }
    }

    @Test fun homeReloadFollowsSuccessfulStopOnlyWhileItsProfileIsVisible() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val release = CompletableDeferred<Unit>()
        val owner = ProgressOwner("profile", "server", "account")
        val stop = ProgressUpdate(owner, "movie", 600_000L, 900_000L, "stopped")
        var visible = owner.profileId
        var recorded = 10_000L
        val reloads = mutableListOf<Long>()
        val writer = progressWriter(scope) { update ->
            if (update.status == "stopped") {
                release.await()
                if (update.itemId == "rejected") throw CinlumException.Network("fixture")
                recorded = update.position
            }
        }
        try {
            val observer = scope.launch {
                writer.refreshAfterHistoryChange({ visible }) { reloads.add(recorded) }
            }
            writer.submit(stop.copy(status = "paused"))
            writer.submit(stop)
            assertTrue(reloads.isEmpty())
            visible = "guest"
            release.complete(Unit)
            assertTrue(reloads.isEmpty())
            visible = owner.profileId
            writer.submit(stop.copy(itemId = "rejected"))
            writer.submit(stop.copy(position = 700_000L))
            assertEquals(listOf(700_000L), reloads)
            observer.cancel()
            writer.submit(stop)
            assertEquals(listOf(700_000L), reloads)
        } finally {
            scope.cancel()
        }
    }

    @Test fun reopeningUsesOnlyOverlappingCheckpointsForTheSessionOwnerAndItem() = runBlocking {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val release = CompletableDeferred<Unit>()
        val writer = progressWriter(scope) { release.await() }
        val owner = ProgressOwner("profile", "server", "account")
        val tick = ProgressUpdate(owner, "movie", 20_000L, 900_000L, "playing")
        val stale = PlaybackSessionInfo("direct", null, null, true, false, emptyList(), "version",
            emptyList(), emptyList(), emptyList(), emptyList(), 10_000L, null, null, owner)
        suspend fun resume(item: String = "movie", viewer: ProgressOwner? = owner) =
            writer.startSession(item) { stale.copy(progressOwner = viewer) }.resumePositionMs
        try {
            writer.submit(tick)
            assertEquals(20_000L, resume()) // already in flight
            writer.submit(tick.copy(position = 600_000L, status = "stopped"))
            writer.submit(tick.copy(position = 0, status = "started"))
            assertEquals(600_000L, resume())
            assertEquals(10_000L, resume(item = "episode"))
            assertEquals(10_000L, resume(viewer = null))
            assertEquals(10_000L, resume(viewer = owner.copy(profileId = "guest")))
            assertEquals(10_000L, resume(viewer = owner.copy(serverId = "other")))
            assertEquals(10_000L, resume(viewer = owner.copy(account = "other")))
            writer.submit(tick.copy(position = 0, status = "paused"))
            assertEquals(0L, resume())
            writer.submit(tick.copy(position = tick.duration, status = "stopped"))
            assertEquals(0L, resume())
            val reopened = writer.startSession("movie") {
                writer.submit(tick.copy(position = 700_000L, status = "stopped"))
                release.complete(Unit) // delivery catches up while the stale request is outstanding
                stale
            }
            assertEquals(700_000L, reopened.resumePositionMs)
            assertEquals(10_000L, resume()) // later requests can see progress from another device
        } finally {
            scope.cancel()
        }
    }

    @Test fun stalledWriteRetainsOnlyLatestTickPerItemAndAccountBetweenTransitions() = runBlocking {
        val scope = CoroutineScope(Dispatchers.IO)
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val finished = CompletableDeferred<Unit>()
        val owner = ProgressOwner("profile", "server", "first")
        val first = ProgressUpdate(owner, "movie", 10_000L, 900_000L, "playing")
        val other = first.copy(owner = owner.copy(account = "second"))
        val episode = first.copy(itemId = "episode")
        val pause = first.copy(position = 610_000L, status = "paused")
        val stop = first.copy(position = 640_000L, status = "stopped")
        val next = other.copy(position = 20_000L, status = "paused")
        val writes = mutableListOf<ProgressUpdate>()
        val writer = progressWriter(scope) { update ->
            started.complete(Unit)
            release.await()
            writes.add(update)
            if (update == next) finished.complete(Unit)
        }
        try {
            withTimeout(5_000) {
                writer.submit(first)
                started.await()
                // Advance a simulated playback clock ten minutes without completing the first write.
                writer.submit(first.copy(position = 20_000L))
                writer.submit(other)
                writer.submit(episode)
                for (tick in 3..60) writer.submit(first.copy(position = tick * 10_000L))
                writer.submit(pause)
                writer.submit(first.copy(position = 620_000L))
                writer.submit(first.copy(position = 630_000L))
                writer.submit(stop)
                writer.submit(first) // replay after stop
                writer.submit(next)
                release.complete(Unit)
                finished.await()
                assertEquals(listOf(
                    first, other, episode, first.copy(position = 600_000L), pause,
                    first.copy(position = 630_000L), stop, first, next
                ), writes)
            }
        } finally {
            scope.cancel()
        }
    }

    @Test fun homeFinishingBeforeReplayRefreshesOnceForTheRecoveredProfile() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val writer = progressWriter(scope) {}
        val replay = CompletableDeferred<Unit>()
        var serverPosition = 20L
        val home = mutableListOf<Long>()
        var attempts = 0
        val recovery = WatchHistoryRecovery(scope, { "profile" }, writer::historyChanged) { profileId ->
            assertEquals("profile", profileId)
            if (++attempts == 1) {
                replay.await()
                serverPosition = 70L
                1
            } else {
                check(attempts == 2) { "A zero-row replay triggered another reload" }
                0
            }
        }
        fun reload() {
            recovery.request()
            home.add(serverPosition)
        }
        try {
            scope.launch { writer.refreshAfterHistoryChange({ "profile" }, ::reload) }
            reload()
            assertEquals(listOf(20L), home)
            replay.complete(Unit)
            assertEquals(listOf(20L, 70L), home)
            assertEquals(2, attempts)
        } finally {
            scope.cancel()
        }
    }

    @Test fun profileSwitchDuringReplayDoesNotRefreshTheNewProfile() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val writer = progressWriter(scope) {}
        val replay = CompletableDeferred<Unit>()
        var active = "original"
        val refreshed = mutableListOf<String>()
        val recovery = WatchHistoryRecovery(scope, { active }, writer::historyChanged) { profileId ->
            assertEquals("original", profileId)
            replay.await()
            2
        }
        try {
            for (profile in listOf("original", "guest")) {
                scope.launch { writer.refreshAfterHistoryChange({ profile }) { refreshed.add(profile) } }
            }
            recovery.request()
            active = "guest"
            replay.complete(Unit)
            assertEquals(listOf("original"), refreshed)
        } finally {
            scope.cancel()
        }
    }

    @Test fun recoveryCoalescesSignalsAndRetriesWhenTheSameNetworkComesBackOnline() {
        val scope = CoroutineScope(Dispatchers.Unconfined)
        val release = CompletableDeferred<Unit>()
        var attempts = 0
        val recovery = WatchHistoryRecovery(scope, { "profile" }, { fail("Nothing was recovered") }) {
            if (++attempts == 1) {
                release.await()
                throw CinlumException.Network("fixture")
            }
            0
        }
        try {
            recovery.networkAvailable()
            recovery.validationChanged(true)
            repeat(10) { recovery.request() }
            assertEquals(1, attempts)
            release.complete(Unit)
            assertEquals(2, attempts)
            recovery.validationChanged(true)
            recovery.validationChanged(false)
            assertEquals(2, attempts)
            recovery.validationChanged(true)
            assertEquals(3, attempts)
            recovery.networkAvailable() // LAN, no public internet validation
            assertEquals(4, attempts)
        } finally {
            scope.cancel()
        }
    }

    @Test fun exitAfterPausedSeekToZeroReplacesTheEarlierCheckpoint() {
        val owner = ProgressOwner("profile", "server", "viewer")
        val reports = mutableListOf<ProgressUpdate>()
        var position = 0L
        var duration = 8_000L
        val progress = PlaybackProgress(owner, "movie", { position }, { duration }, reports::add)
        progress.stop() // never started
        progress.onIsPlayingChanged(true)
        position = -1L
        progress.tick()
        position = 2_000L
        duration = 0L
        progress.tick()
        duration = 8_000L
        progress.onIsPlayingChanged(false)
        progress.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        position = 0L
        progress.stop()
        assertEquals(listOf(
            ProgressUpdate(owner, "movie", 0L, 8_000L, "started"),
            ProgressUpdate(owner, "movie", 2_000L, 8_000L, "paused"),
            ProgressUpdate(owner, "movie", 0L, 8_000L, "stopped")
        ), reports)
    }

    @Test fun shortClipEndsBeforeTimerAndDisposalDoesNotReportTwice() {
        val reports = mutableListOf<String>()
        val owner = ProgressOwner("profile", "server", "viewer")
        val progress = PlaybackProgress(owner, "movie", { 1L }, { 10L }) { reports.add(it.status) }
        progress.stop() // failed prepare
        assertTrue(reports.isEmpty())
        progress.onIsPlayingChanged(true)
        progress.onIsPlayingChanged(false)
        progress.onPlaybackStateChanged(Player.STATE_ENDED)
        assertEquals(listOf("started", "stopped"), reports)
        progress.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        progress.stop() // disposed
        assertEquals(listOf("started", "stopped"), reports)

        progress.onIsPlayingChanged(true) // replay, then early exit
        progress.tick()
        progress.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        progress.stop()
        assertEquals(listOf("started", "stopped", "started", "playing", "paused", "stopped"), reports)
    }
}
