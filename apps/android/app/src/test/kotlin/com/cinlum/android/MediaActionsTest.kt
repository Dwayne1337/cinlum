package com.cinlum.android

import org.junit.Assert.*
import org.junit.Test
import uniffi.cinlum_core.MediaType

class MediaActionsTest {
    @Test fun synopsisTogglesOnlyIfThereAreMoreThanTwoSentences() {
        assertNull(synopsisPreview("One short sentence."))
        assertNull(synopsisPreview("Er kommt. Sie geht!   "))
        assertEquals("Er kommt. Sie geht!", synopsisPreview("Er kommt. Sie geht! Und dann?"))
        assertEquals("First? Second.", synopsisPreview("First? Second.\nThird."))
    }

    @Test fun actionsDependOnPlayableAndWatchableTypes() {
        assertTrue(MediaType.EPISODE.canPlay)
        assertTrue(MediaType.EPISODE.canMarkWatched)
        assertFalse(MediaType.SEASON.canPlay)
        assertTrue(MediaType.SEASON.canMarkWatched)
        assertTrue(MediaType.TRACK.canPlay)
        assertFalse(MediaType.TRACK.canMarkWatched)
        assertFalse(MediaType.FOLDER.canMarkWatched)
    }

    @Test fun onlyCatalogIdsOfTheRightTypeGoToWatchlist() {
        assertEquals("abcd", watchlistKey(MediaType.MOVIE, "plex://movie/abcd"))
        assertEquals("abcd", watchlistKey(MediaType.SHOW, "plex://show/abcd"))
        assertNull(watchlistKey(MediaType.SHOW, "plex://movie/abcd"))
        assertNull(watchlistKey(MediaType.EPISODE, "plex://episode/abcd"))
        assertNull(watchlistKey(MediaType.MOVIE, "plex://movie/a/b"))
        assertNull(watchlistKey(MediaType.MOVIE, "plex://movie/"))
        assertNull(watchlistKey(MediaType.MOVIE, null))
    }

    @Test fun phonePinchCatchesHoldsAndReleasesFillLikeIos() {
        // A 16:9 video on a landscape 4:3 tablet fills at 4/3.
        val tablet = (16f / 9f) / (4f / 3f)
        assertEquals(tablet, phoneZoom(1.30f, 1.24f, tablet, false))
        assertEquals(tablet, phoneZoom(1.46f, 1.45f, tablet, true))
        assertEquals(1.4f, phoneZoom(1.34f, 1.3f, 1.4f, false))
        assertEquals(1.4f, phoneZoom(1.5f, 1.4f, 1.4f, false))
        assertEquals(1.54f, phoneZoom(1.54f, 1.4f, 1.4f, false))
        assertEquals(1.4f, phoneZoom(1.54f, 1.54f, 1.4f, true))
        assertEquals(1f, phoneZoom(1.02f, 1.08f, 1.08f, true))
        assertEquals(3.15f, phoneZoom(3.1f, 3f, 3.15f, false))
        assertEquals(2f, phoneZoom(3f, 1f, 1.4f, false))
    }
}
