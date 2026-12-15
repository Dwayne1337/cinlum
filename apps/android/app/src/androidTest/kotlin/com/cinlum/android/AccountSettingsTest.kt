package com.cinlum.android

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.cinlum_core.PlexPinAuth

@RunWith(AndroidJUnit4::class)
class AccountSettingsTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private fun fixture(content: @Composable () -> Unit) {
        compose.runOnUiThread {
            compose.activity.setContent {
                Column(Modifier.safeDrawingPadding()) { content() }
            }
        }
    }

    @Test fun pendingSaveBlocksZoomReset() {
        val saving = mutableStateOf(true)
        val saved = mutableStateOf(2.0)
        val writes = mutableListOf<Double>()
        fixture {
            ZoomSetting(saved.value, saving.value) {
                writes.add(it)
                saved.value = it
            }
        }
        compose.onNodeWithText("Reset").assertIsNotEnabled().performTouchInput { click() }
        compose.onNodeWithText("200%").assertIsDisplayed()
        compose.runOnIdle {
            assertEquals(emptyList<Double>(), writes)
            saving.value = false
        }
        compose.onNodeWithText("Reset").assertIsEnabled().performClick()
        compose.onNodeWithText("100%").assertIsDisplayed()
        compose.runOnIdle { assertEquals(listOf(1.0), writes) }
    }

    @Test fun failedZoomSavesReturnToThePersistedValueEveryTime() {
        val saving = mutableStateOf(false)
        val writes = mutableListOf<Double>()
        fixture {
            ZoomSetting(1.0, saving.value) {
                writes.add(it)
                saving.value = true
            }
        }
        val slider = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsActions.SetProgress))
        for (requested in listOf(2f, 1.5f)) {
            slider.performSemanticsAction(SemanticsActions.SetProgress) { assertTrue(it(requested)) }
            compose.onNodeWithText("Reset").assertIsNotEnabled()
            compose.runOnIdle {
                assertEquals(requested.toDouble(), writes.last(), 0.001)
                // A failed write completes without publishing new settings.
                saving.value = false
            }
            slider.assertIsEnabled()
            compose.onNodeWithText("100%").assertIsDisplayed()
        }
        compose.runOnIdle { assertEquals(2, writes.size) }
    }

    @Test fun missingBrowserKeepsThePlexCodeVisible() {
        val handler = object : UriHandler {
            override fun openUri(uri: String) = throw IllegalArgumentException("No browser")
        }
        fixture {
            CompositionLocalProvider(LocalUriHandler provides handler) {
                PlexCode(PlexPinAuth(1L, "ABCD", "https://example.invalid"))
            }
        }
        compose.onNodeWithText("Open Plex").performClick()
        compose.onNodeWithText("ABCD").assertIsDisplayed()
        compose.onNodeWithText("No browser available.", substring = true).assertIsDisplayed()
        compose.onNodeWithText("Open Plex").assertIsEnabled()
    }
}
