package com.cinlum.android

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

/** Exercises the installed app and its real Rust/JNI bootstrap on a clean emulator. */
@RunWith(AndroidJUnit4::class)
class FirstLaunchTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    @Test fun providerFormsAndNavigation() {
        compose.waitUntil(20_000) {
            compose.onAllNodesWithText("Welcome to Cinlum").fetchSemanticsNodes().isNotEmpty()
        }
        compose.onNodeWithText("Welcome to Cinlum").assertIsDisplayed()
        for (tab in listOf("Home", "Library", "Watchlist", "Search", "Settings")) {
            compose.onNode(hasText(tab) and hasClickAction()).assertIsDisplayed()
        }
        compose.onNode(hasText("Watchlist") and hasClickAction()).performClick()
        compose.onNodeWithText("Sign in to see your watchlist").assertIsDisplayed()
        compose.onNodeWithText("Connect Plex").performClick()
        compose.onNodeWithText("Sign In with Plex").assertIsDisplayed()
        compose.onNodeWithText("Close").performClick()
        compose.onNode(hasText("Home") and hasClickAction()).performClick()
        compose.onNodeWithText("Profiles").assertDoesNotExist()
        compose.onNodeWithText("Add server", useUnmergedTree = false).performClick()
        compose.onNodeWithText("Sign In with Plex").assertIsDisplayed()
        compose.onNodeWithText("Jellyfin").performClick()
        compose.onNodeWithText("Server URL").assertIsDisplayed()
        compose.onNodeWithText("Username").assertIsDisplayed()
        compose.onNodeWithText("Connect").assertIsNotEnabled()
        compose.onNodeWithText("Scan LAN").assertExists()
        compose.onNodeWithText("Quick Connect").assertIsNotEnabled()
        compose.onNodeWithText("Server URL").performTextInput("https://media.example.invalid")
        compose.onNodeWithText("Username").performTextInput("fixture-viewer")
        val password = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.Password))
        password.performTextInput("fixture-password")
        password.assert(hasSetTextAction())
        compose.onNodeWithText("Connect").assertIsEnabled()
        // Never submit these values: this smoke suite must stay independent of servers.
        compose.onNodeWithText("Quick Connect").assertIsEnabled()
        compose.onNodeWithText("Emby").performScrollTo().performClick()
        compose.onNodeWithText("Quick Connect").assertDoesNotExist()
        compose.onNodeWithText("fixture-viewer").assertDoesNotExist()
        compose.onNodeWithText("Connect").assertIsNotEnabled()
        compose.onNodeWithText("Close").performClick()
        compose.onNodeWithText("Welcome to Cinlum").assertIsDisplayed()
    }
}
