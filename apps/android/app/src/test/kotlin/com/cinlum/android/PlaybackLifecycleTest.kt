package com.cinlum.android

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.media3.common.Player
import org.junit.Assert.*
import org.junit.Test

class PlaybackLifecycleTest {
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

    @Test fun shortClipEndsBeforeTimerAndDisposalDoesNotReportTwice() {
        val reports = mutableListOf<String>()
        val progress = PlaybackProgress { reports.add(it) }
        progress.stop() // failed prepare
        assertTrue(reports.isEmpty())
        progress.onIsPlayingChanged(true)
        progress.onIsPlayingChanged(false)
        progress.onPlaybackStateChanged(Player.STATE_ENDED)
        assertEquals(listOf("stopped"), reports)
        progress.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        progress.stop() // disposed
        assertEquals(listOf("stopped"), reports)

        progress.onIsPlayingChanged(true) // replay, then early exit
        progress.tick()
        progress.onPlayWhenReadyChanged(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        progress.stop()
        assertEquals(listOf("stopped", "playing", "paused", "stopped"), reports)
    }
}
