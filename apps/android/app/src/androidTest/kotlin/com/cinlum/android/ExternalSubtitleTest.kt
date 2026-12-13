package com.cinlum.android

import android.util.Base64
import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.media3.common.C
import androidx.media3.common.MimeTypes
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

    @Test fun optionsOfferTheExternalSrtAlongsideTheEmbeddedMp4Track() {
        // Two seconds of generated black video with an embedded French mov_text track.
        val video = fixture("subtitles.mp4", MimeTypes.VIDEO_MP4)
        val external = MediaStream("2", 2, StreamKind.SUBTITLE, "srt", "External English",
            "English", "en", false, false, false, true, fixture("english.srt", MimeTypes.APPLICATION_SUBRIP),
            null, null, null, null)
        val session = PlaybackSessionInfo(video, null, "mp4", true, false, emptyList(), "1",
            emptyList(), listOf(external), emptyList(), emptyList(), 0L, null, null, progressOwner = null)
        val source = session.playerItem(video)
        val config = requireNotNull(source.localConfiguration).subtitleConfigurations.single()
        assertEquals(MimeTypes.APPLICATION_SUBRIP, config.mimeType)
        assertEquals("en", config.language)
        val player = compose.runOnUiThread { ExoPlayer.Builder(compose.activity).build() }
        try {
            compose.runOnUiThread {
                player.setMediaItem(source)
                player.prepare()
            }
            compose.waitUntil(20_000) {
                compose.runOnUiThread { player.currentTracks.groups.count { it.type == C.TRACK_TYPE_TEXT } == 2 }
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
            list.performScrollToNode(hasText("External English", substring = true))
            compose.onNodeWithText("External English", substring = true).assertIsEnabled().performClick()
            compose.waitUntil(10_000) {
                compose.runOnUiThread {
                    player.currentTracks.groups.any { group ->
                        group.type == C.TRACK_TYPE_TEXT && group.isSelected &&
                            group.getTrackFormat(0).label == "External English"
                    }
                }
            }
        } finally {
            compose.runOnUiThread { player.release() }
        }
    }
}
