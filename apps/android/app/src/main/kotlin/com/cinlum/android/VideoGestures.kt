package com.cinlum.android

import android.content.Context
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import uniffi.cinlum_core.VideoFit
import kotlin.math.hypot
import kotlin.math.roundToInt

val VideoFit.label get() = name.lowercase().replaceFirstChar { it.uppercase() }
val speeds = listOf(0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0)
fun speedLabel(value: Double) = value.toString().removeSuffix(".0") + "×"
fun zoomLabel(value: Float) = "${(value * 100).roundToInt()}%"

fun scaledZoom(previous: Float, factor: Float): Float =
    if (factor.isFinite() && factor > 0) (previous * factor).coerceIn(0.5f, 3f) else previous

fun tapSkip(fraction: Float): Long = when {
    fraction < 0.4f -> -10_000L
    fraction > 0.6f -> 10_000L
    else -> 0L
}

/** Intercept a pinch before PlayerView consumes it. Keep controls at device scale. */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class VideoGestures(context: Context) : FrameLayout(context) {
    var onZoom: (Float) -> Unit = {}
    val video = PlayerView(context).also { addView(it, LayoutParams(-1, -1)) }
    private var pinching = false
    private var zoom = 1f

    fun render(fit: VideoFit, scale: Float) {
        video.resizeMode = when (fit) {
            VideoFit.FIT -> AspectRatioFrameLayout.RESIZE_MODE_FIT
            VideoFit.FILL -> AspectRatioFrameLayout.RESIZE_MODE_ZOOM
            VideoFit.STRETCH -> AspectRatioFrameLayout.RESIZE_MODE_FILL
        }
        zoom = scale
        // Scale the fitted frame so zoom also fills the black bars. The
        // transport bar and track menu are siblings and stay at device scale.
        (video.videoSurfaceView?.parent as? FrameLayout)?.apply {
            scaleX = scale
            scaleY = scale
        }
    }

    private var startDistance = 0f
    private var startZoom = 1f
    private fun distance(event: MotionEvent) = hypot(
        event.getX(0) - event.getX(1), event.getY(0) - event.getY(1)
    )

    private val taps = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(event: MotionEvent) = true
        override fun onDoubleTap(event: MotionEvent): Boolean {
            if (event.y < height * 0.18f || event.y > height * 0.82f) return false
            val skip = tapSkip(event.x / width.coerceAtLeast(1))
            val player = video.player ?: return false
            if (skip == 0L) return false
            val end = player.duration.takeIf { it > 0 } ?: Long.MAX_VALUE
            player.seekTo((player.currentPosition + skip).coerceIn(0, end))
            video.showController()
            return true
        }
    })

    init {
        // Fill can lay out the content frame beyond the viewport even at 1x.
        // Keep Media3's cue handling and styling, but position cues within the player.
        val subtitles = video.subtitleView
        val overlay = video.overlayFrameLayout
        if (subtitles != null && overlay != null) {
            (subtitles.parent as ViewGroup).removeView(subtitles)
            overlay.addView(subtitles, LayoutParams(-1, -1))
        }

        // PlayerView receives only streams its child controls didn't consume.
        // Always return false so PlayerView still handles performClick and accessibility.
        video.setOnTouchListener { _, event ->
            taps.onTouchEvent(event)
            false
        }
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) pinching = false
        if (!pinching && event.pointerCount > 1) {
            pinching = true
            startDistance = distance(event)
            startZoom = zoom
            val cancel = MotionEvent.obtain(event)
            cancel.action = MotionEvent.ACTION_CANCEL
            super.dispatchTouchEvent(cancel)
            cancel.recycle()
        }
        if (pinching) {
            if (event.actionMasked == MotionEvent.ACTION_MOVE && event.pointerCount == 2 && startDistance > 0) {
                onZoom(scaledZoom(startZoom, distance(event) / startDistance))
            }
            return true
        }
        return super.dispatchTouchEvent(event)
    }
}
