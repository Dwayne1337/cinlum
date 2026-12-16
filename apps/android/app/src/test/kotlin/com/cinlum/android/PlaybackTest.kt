package com.cinlum.android

import androidx.media3.common.MimeTypes
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import uniffi.cinlum_core.MediaStream
import uniffi.cinlum_core.StreamKind
import org.junit.Test

class PlaybackTest {
    @Test fun changingReadAheadKeepsTheByteLimitAndRestoresAutomatic() {
        val target = BufferTarget(1024)
        assertNull(target.continueLoading(45_000_000, 512))
        target.seconds = 30
        assertEquals(false, target.continueLoading(45_000_000, 512))
        target.seconds = 300
        assertEquals(true, target.continueLoading(45_000_000, 512))
        assertEquals(false, target.continueLoading(300_000_000, 512))
        assertEquals(false, target.continueLoading(45_000_000, 1024))
        assertEquals(true, target.atLimit(1024))
        target.seconds = null
        assertEquals(false, target.atLimit(1024))
        assertNull(target.continueLoading(45_000_000, 512))
    }

    @Test fun onlySupportedSidecarsBecomeSubtitleConfigurations() {
        val stream = MediaStream("1", 1, StreamKind.SUBTITLE, "SRT", "English", "English", "en",
            false, false, false, true, "https://example.invalid/library/streams/1", null, null, null, null)
        assertEquals(MimeTypes.APPLICATION_SUBRIP, stream.externalSubtitleMimeType())
        assertEquals(MimeTypes.TEXT_VTT, stream.copy(codec = "webvtt").externalSubtitleMimeType())
        assertEquals(MimeTypes.TEXT_SSA, stream.copy(codec = "ass").externalSubtitleMimeType())
        assertEquals(MimeTypes.APPLICATION_TTML, stream.copy(codec = "ttml").externalSubtitleMimeType())
        assertNull(stream.copy(codec = "pgs").externalSubtitleMimeType())
        assertNull(stream.copy(kind = StreamKind.AUDIO).externalSubtitleMimeType())
        assertNull(stream.copy(externalUrl = null, isExternal = false).externalSubtitleMimeType())
        assertNull(stream.copy(externalUrl = " ").externalSubtitleMimeType())
    }

    @Test fun pinchAccumulatesAndKeepsControlsInRange() {
        assertEquals(2.25f, scaledZoom(scaledZoom(1f, 1.5f), 1.5f))
        assertEquals(0.5f, scaledZoom(1f, 0.1f))
        assertEquals(3f, scaledZoom(2f, 2f))
        assertEquals(2f, scaledZoom(2f, Float.NaN))
        assertEquals("125%", zoomLabel(1.25f))
    }

    @Test fun doubleTapLeavesTheMiddleForTransportControls() {
        assertEquals(-10_000L, tapSkip(0.25f))
        assertEquals(0L, tapSkip(0.5f))
        assertEquals(10_000L, tapSkip(0.85f))
    }
}
