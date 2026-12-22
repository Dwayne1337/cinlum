package com.cinlum.android

import android.content.Context
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.media3.ui.AspectRatioFrameLayout
import androidx.media3.ui.PlayerView
import uniffi.cinlum_core.VideoFit
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

val VideoFit.label get() = name.lowercase().replaceFirstChar { it.uppercase() }
val speeds = listOf(0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0)
fun speedLabel(value: Double) = value.toString().removeSuffix(".0") + "×"
fun zoomLabel(value: Float) = "${(value * 100).roundToInt()}%"

fun scaledZoom(previous: Float, factor: Float): Float =
    if (factor.isFinite() && factor > 0) (previous * factor).coerceIn(0.5f, 3f) else previous

// All pinch thresholds and the HUD are relative to the aspect-fit image.
internal fun phoneZoom(proposed: Float, current: Float, fill: Float, release: Boolean): Float {
    val scale = proposed.coerceIn(1f, maxOf(2f, fill))
    if (scale <= 1.01f) return 1f
    val tolerance = when {
        release -> 0.12f
        abs(current - fill) < 0.001f -> 0.09f
        else -> 0.05f
    }
    val radius = minOf(tolerance * fill, (fill - 1f) * 0.6f)
    if (fill > 1.01f && abs(scale - fill) <= radius) return fill
    return if (release && scale < 1.05f) 1f else scale
}

fun tapSkip(fraction: Float): Long = when {
    fraction < 0.4f -> -10_000L
    fraction > 0.6f -> 10_000L
    else -> 0L
}

/** Intercept a pinch before PlayerView consumes it. Keep controls at device scale. */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class VideoGestures(context: Context) : FrameLayout(context) {
    var onZoom: (VideoFit, Float, String, Boolean) -> Unit = { _, _, _, _ -> }
    private var mode = VideoFit.FIT
    val video = PlayerView(context).also { addView(it, LayoutParams(-1, -1)) }
    private var pinching = false
    private var zoom = 1f

    fun render(fit: VideoFit, scale: Float) {
        video.resizeMode = when (fit) {
            VideoFit.FIT -> AspectRatioFrameLayout.RESIZE_MODE_FIT
            VideoFit.FILL -> AspectRatioFrameLayout.RESIZE_MODE_ZOOM
            VideoFit.STRETCH -> AspectRatioFrameLayout.RESIZE_MODE_FILL
        }
        mode = fit
        zoom = scale
        // Scale the fitted frame so zoom also fills the black bars. The
        // transport bar and track menu are siblings and stay at device scale.
        (video.videoSurfaceView?.parent as? FrameLayout)?.apply {
            scaleX = scale
            scaleY = scale
        }
    }

    private var pinchFill: Float? = null
    private var target = 1f
    private var finished = false

    private fun fillScale(): Float? {
        if (mode == VideoFit.STRETCH) return null
        val size = video.player?.videoSize ?: return null
        if (size.width <= 0 || size.height <= 0 || width <= 0 || height <= 0) return null
        val aspect = size.width * size.pixelWidthHeightRatio / size.height
        val ratio = (width.toFloat() / height) / aspect
        return maxOf(ratio, 1f / ratio).takeIf { it.isFinite() }
    }

    private fun pinch(factor: Float, release: Boolean) {
        val fill = pinchFill
        if (fill == null) {
            val scale = scaledZoom(startZoom, factor)
            target = scale
            onZoom(mode, scale, zoomLabel(scale), release)
            return
        }
        target = phoneZoom(startZoom * factor, target, fill, release)
        val snapped = fill > 1.01f && target == fill
        val useFill = snapped || target > 3f
        val label = (if (snapped) "Fill · " else "") + zoomLabel(target)
        onZoom(if (useFill) VideoFit.FILL else VideoFit.FIT, if (useFill) target / fill else target, label, release)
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
        // The thumbnail and system PiP have their own controls. Gestures here
        // must never change the full player's remembered framing.
        if (!video.useController) return false
        if (event.actionMasked == MotionEvent.ACTION_DOWN) pinching = false
        if (!pinching && event.pointerCount > 1) {
            pinching = true
            startDistance = distance(event)
            finished = false
            pinchFill = fillScale()
            startZoom = zoom * (if (mode == VideoFit.FILL) pinchFill ?: 1f else 1f)
            target = startZoom
            val cancel = MotionEvent.obtain(event)
            cancel.action = MotionEvent.ACTION_CANCEL
            super.dispatchTouchEvent(cancel)
            cancel.recycle()
        }
        if (pinching) {
            if (finished) return true
            val action = event.actionMasked
            val release = action == MotionEvent.ACTION_POINTER_UP || action == MotionEvent.ACTION_UP ||
                action == MotionEvent.ACTION_CANCEL
            if (event.pointerCount == 2 && startDistance > 0 && (action == MotionEvent.ACTION_MOVE || release)) {
                pinch(distance(event) / startDistance, release)
            } else if (release) {
                pinch(target / startZoom, true)
            }
            finished = release
            return true
        }
        return super.dispatchTouchEvent(event)
    }
}
