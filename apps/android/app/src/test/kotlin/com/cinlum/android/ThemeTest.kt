package com.cinlum.android

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.cinlum_core.CinlumEngine
import uniffi.cinlum_core.ThemeMode

class ThemeTest {
    @get:Rule val folder = TemporaryFolder()

    @Test fun followsSystemUnlessOverridden() {
        for (dark in listOf(false, true)) {
            val expected = if (dark) ThemeMode.DARK else ThemeMode.LIGHT
            assertSame(palette(expected, dark), palette(ThemeMode.SYSTEM, dark))
            for (fixed in listOf(ThemeMode.DARK, ThemeMode.LIGHT, ThemeMode.OLED)) {
                assertSame(palette(fixed, dark), palette(fixed, !dark))
            }
        }
    }

    @Test fun textContrastOnCardsAndPages() {
        fun check(foreground: Color, background: Color) {
            val a = foreground.luminance()
            val b = background.luminance()
            val ratio = (maxOf(a, b) + 0.05f) / (minOf(a, b) + 0.05f)
            assertTrue("$foreground on $background has contrast $ratio", ratio >= 4.5f)
        }
        check(Color(0xFF111318), Gold)
        for (mode in ThemeMode.entries) {
            val colors = palette(mode, false)
            check(colors.onPrimary, colors.primary)
            check(colors.onBackground, colors.background)
            check(colors.onSurface, colors.surface)
            for (surface in listOf(colors.surface, colors.background, colors.surfaceContainerHigh)) {
                check(colors.primary, surface)
                check(colors.onSurfaceVariant, surface)
                check(colors.error, surface)
            }
        }
    }

    @Test fun savedAppearanceBelongsToTheActiveProfile() = runBlocking {
        CinlumEngine(folder.root.absolutePath).use { engine ->
            val owner = engine.activeProfile()
            assertEquals(ThemeMode.SYSTEM, engine.getSettings().themeMode)
            engine.saveSettings(engine.getSettings().copy(themeMode = ThemeMode.DARK))
            val guest = engine.createProfile("Guest", null, null, null)
            engine.switchProfileAuthenticated(guest.id, null)
            assertEquals(ThemeMode.SYSTEM, engine.getSettings().themeMode)
            engine.switchProfileAuthenticated(owner.id, null)
            assertEquals(ThemeMode.DARK, engine.getSettings().themeMode)
        }
    }
}
