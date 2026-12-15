package com.cinlum.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import okhttp3.HttpUrl.Companion.toHttpUrl
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class PlaybackTransportTest {
    @Test fun androidStartupLoadsThePackagedPublicSuffixList() {
        // OkHttp 5 reads an Android asset via AndroidX Startup. Exercise the
        // installed app without manually initializing the library or using DNS.
        assertEquals("example.co.uk", "https://media.example.co.uk".toHttpUrl().topPrivateDomain())
        assertNull("https://co.uk".toHttpUrl().topPrivateDomain())
    }
}
