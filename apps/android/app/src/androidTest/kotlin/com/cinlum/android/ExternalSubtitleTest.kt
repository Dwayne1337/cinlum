package com.cinlum.android

import android.graphics.Rect
import android.util.Base64
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.C
import androidx.media3.common.MimeTypes
import androidx.media3.common.Player
import androidx.media3.common.text.CueGroup
import androidx.media3.exoplayer.ExoPlayer
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.cinlum_core.*

@RunWith(AndroidJUnit4::class)
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class ExternalSubtitleTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private fun fixture(name: String, mime: String): String {
        val assets = InstrumentationRegistry.getInstrumentation().context.assets
        val bytes = assets.open(name).use { it.readBytes() }
        return "data:$mime;base64," + Base64.encodeToString(bytes, Base64.NO_WRAP)
    }

    private fun subtitleSession(): PlaybackSessionInfo {
        // Two seconds of generated 4:3 black video with an embedded French mov_text track.
        val video = fixture("subtitles.mp4", MimeTypes.VIDEO_MP4)
        val external = MediaStream("2", 2, StreamKind.SUBTITLE, "srt", "External English",
            "English", "en", false, false, false, true, fixture("english.srt", MimeTypes.APPLICATION_SUBRIP),
            null, null, null, null)
        return PlaybackSessionInfo(video, null, "mp4", true, false, emptyList(), "1",
            emptyList(), listOf(external), emptyList(), emptyList(), 0L, null, null, progressOwner = null)
    }

    @Test fun decodedVideoRendersWithUpscalingEnabled() {
        val session = subtitleSession()
        val gestures = compose.runOnUiThread { VideoGestures(compose.activity) }
        val player = compose.runOnUiThread { ExoPlayer.Builder(compose.activity).build() }
        var rendered = false
        try {
            compose.runOnUiThread {
                gestures.video.player = player
                compose.activity.setContent {
                    AndroidView({ gestures }, Modifier.requiredSize(256.dp, 144.dp))
                }
                player.addListener(object : Player.Listener {
                    override fun onRenderedFirstFrame() { rendered = true }
                })
                player.setVideoEffects(listOf(VideoUpscaler("anime4k_fast")))
                player.setMediaItem(session.playerItem(session.streamUrl))
                player.prepare()
                player.play()
            }
            compose.waitUntil(30000) { compose.runOnUiThread { rendered || player.playerError != null } }
            compose.runOnUiThread {
                assertNull(player.playerError)
                assertTrue(rendered)
            }
        } finally {
            compose.runOnUiThread {
                gestures.video.player = null
                player.release()
            }
        }
    }

    @Test fun delayedExternalCueFollowsTheVideoClock() {
        val session = subtitleSession()
        val player = compose.runOnUiThread {
            val app = compose.activity.application as CinlumApplication
            val defaults = app.engine.getSettings().playbackDefaults.copy(subtitleDelayMs = 600)
            ExoPlayer.Builder(compose.activity, timedRenderers(compose.activity, defaults)).build()
        }
        var firstCue = -1L
        try {
            compose.runOnUiThread {
                player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                    .setPreferredTextLanguage("en").build()
                player.addListener(object : Player.Listener {
                    override fun onCues(cueGroup: CueGroup) {
                        if (firstCue < 0 && cueGroup.cues.any { it.text.toString() == "External English" })
                            firstCue = player.currentPosition
                    }
                })
                player.setMediaItem(session.playerItem(session.streamUrl))
                player.prepare()
                player.play()
            }
            compose.waitUntil(15000) { compose.runOnUiThread { firstCue >= 0 } }
            assertTrue("First cue at $firstCue ms", firstCue in 450L..1100L)
        } finally { compose.runOnUiThread { player.release() } }
    }

    @Test fun externalSrtStaysInsideWideViewportInFillAndFit() {
        val session = subtitleSession()
        val gestures = compose.runOnUiThread { VideoGestures(compose.activity) }
        val player = compose.runOnUiThread { ExoPlayer.Builder(compose.activity).build() }
        try {
            compose.runOnUiThread {
                gestures.video.useController = false
                gestures.video.player = player
                compose.activity.setContent {
                    AndroidView({ gestures }, Modifier.requiredSize(256.dp, 144.dp))
                }
                player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
                    .setPreferredTextLanguage("en").build()
                // Hold the first cue while the video is resized.
                player.addListener(object : Player.Listener {
                    override fun onCues(cueGroup: CueGroup) {
                        if (cueGroup.cues.isNotEmpty()) player.pause()
                    }
                })
                player.setMediaItem(session.playerItem(session.streamUrl))
                player.prepare()
                player.play()
            }
            compose.waitUntil(20_000) {
                compose.runOnUiThread {
                    player.videoSize.width > 0 &&
                        player.currentCues.cues.any { it.text.toString() == "External English" }
                }
            }
            for ((fit, zoom) in listOf(VideoFit.FILL to 1f, VideoFit.FILL to 1.5f, VideoFit.FIT to 1f)) {
                compose.runOnUiThread { gestures.render(fit, zoom) }
                compose.runOnIdle {
                    val frame = gestures.findViewById<View>(androidx.media3.ui.R.id.exo_content_frame)
                    if (fit == VideoFit.FILL) assertTrue(frame.height > gestures.height)
                    else assertTrue(frame.width < gestures.width)
                    assertEquals(zoom, frame.scaleX)
                    assertEquals(zoom, frame.scaleY)
                    val subtitles = requireNotNull(gestures.video.subtitleView)
                    val visible = Rect()
                    assertTrue(subtitles.isShown)
                    assertEquals(1f, subtitles.scaleX)
                    assertEquals(1f, subtitles.scaleY)
                    assertTrue(subtitles.getLocalVisibleRect(visible))
                    assertEquals(Rect(0, 0, gestures.width, gestures.height), visible)
                    assertEquals(gestures.width, subtitles.width)
                    assertEquals(gestures.height, subtitles.height)
                    assertTrue(player.currentCues.cues.any { it.text.toString() == "External English" })
                }
            }
        } finally {
            compose.runOnUiThread {
                gestures.video.player = null
                player.release()
            }
        }
    }

    @Test fun optionsSwitchBetweenEmbeddedExternalAndForcedTracksAndOff() {
        val base = subtitleSession()
        val german = base.subtitleStreams.single().copy(id = "3", index = 3, displayTitle = "German",
            language = "German", languageCode = "de", isForced = true)
        val session = base.copy(subtitleStreams = base.subtitleStreams + german)
        val source = session.playerItem(session.streamUrl)
        val config = requireNotNull(source.localConfiguration).subtitleConfigurations.first()
        assertEquals(MimeTypes.APPLICATION_SUBRIP, config.mimeType)
        assertEquals("en", config.language)
        val player = compose.runOnUiThread { ExoPlayer.Builder(compose.activity).build() }
        try {
            compose.runOnUiThread {
                player.setMediaItem(source)
                player.prepare()
            }
            compose.waitUntil(20_000) {
                compose.runOnUiThread { player.currentTracks.groups.count { it.type == C.TRACK_TYPE_TEXT } == 3 }
            }
            compose.runOnUiThread {
                val tracks = player.currentTracks
                compose.activity.setContent {
                    PlayerOptions(player, tracks, session, false, VideoFit.FIT, 1f, 1.0, {}, {}, {})
                }
            }
            val list = compose.onNode(hasScrollToIndexAction())
            list.performScrollToNode(hasText("fr", substring = true))
            compose.onNodeWithText("fr", substring = true).assertExists()
            for ((label, language) in listOf("External English" to "en", "German · de · Forced" to "de", "fr" to "fr")) {
                list.performScrollToNode(hasText(label, substring = true))
                compose.onNodeWithText(label, substring = true).assertIsEnabled().performClick()
                compose.waitUntil(10_000) {
                    compose.runOnUiThread {
                        player.currentTracks.groups.any { group ->
                            group.type == C.TRACK_TYPE_TEXT && group.isSelected &&
                                group.getTrackFormat(0).language == language
                        }
                    }
                }
            }
            list.performScrollToNode(hasText("Off"))
            compose.onNodeWithText("Off").performClick()
            compose.waitUntil(10_000) {
                compose.runOnUiThread { !player.currentTracks.isTypeSelected(C.TRACK_TYPE_TEXT) }
            }
        } finally {
            compose.runOnUiThread { player.release() }
        }
    }
}
