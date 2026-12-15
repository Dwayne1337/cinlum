package com.cinlum.android

import android.graphics.Rect
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class VideoGesturesTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    @Test fun rewindPressesAndSurfaceDoubleTapSeekIndependently() {
        val gestures = compose.runOnUiThread { VideoGestures(compose.activity) }
        val player = compose.runOnUiThread { ExoPlayer.Builder(compose.activity).build() }
        var position = 60_000L
        try {
            compose.runOnUiThread {
                val paused = object : ForwardingPlayer(player) {
                    override fun isCommandAvailable(command: Int) =
                        command == Player.COMMAND_SEEK_BACK || super.isCommandAvailable(command)
                    override fun getCurrentPosition() = position
                    override fun seekBack() { position -= 10_000L }
                    override fun seekTo(positionMs: Long) { position = positionMs }
                }
                gestures.video.apply {
                    setControllerAnimationEnabled(false)
                    setShowNextButton(false)
                    setShowPreviousButton(false)
                    this.player = paused
                    showController()
                }
                compose.activity.setContent {
                    AndroidView({ gestures }, Modifier.requiredSize(360.dp))
                }
            }
            compose.runOnIdle {
                val rewind = gestures.findViewById<View>(androidx.media3.ui.R.id.exo_rew_with_amount)
                assertTrue(rewind.isShown && rewind.isEnabled)
                val bounds = Rect()
                rewind.getDrawingRect(bounds)
                gestures.offsetDescendantRectToMyCoords(rewind, bounds)
                assertTrue(bounds.centerX() < gestures.width * 0.4f)
                gestures.doubleTap(bounds.exactCenterX(), bounds.exactCenterY())
            }
            compose.runOnIdle {
                assertEquals(40_000L, position)
                gestures.doubleTap(gestures.width * 0.9f, gestures.height * 0.3f)
                assertEquals(50_000L, position)
            }
        } finally {
            compose.runOnUiThread {
                gestures.video.player = null
                player.release()
            }
        }
    }

    private fun VideoGestures.doubleTap(x: Float, y: Float) {
        val start = SystemClock.uptimeMillis()
        repeat(2) { index ->
            val down = start + index * 100L
            for ((action, time) in listOf(MotionEvent.ACTION_DOWN to down, MotionEvent.ACTION_UP to down + 20L)) {
                val event = MotionEvent.obtain(down, time, action, x, y, 0)
                try {
                    assertTrue(dispatchTouchEvent(event))
                } finally {
                    event.recycle()
                }
            }
        }
    }
}
