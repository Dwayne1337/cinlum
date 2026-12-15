package com.cinlum.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.UUID
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.cinlum_core.CinlumEngine

/** Checks the APK's actual ABI library, generated bindings and SQLite persistence. */
@RunWith(AndroidJUnit4::class)
class NativeCoreTest {
    @Test fun profilesPersistAcrossNativeEngineRecreation() = runBlocking {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val data = File(context.cacheDir, "native-test-" + UUID.randomUUID())
        check(data.mkdirs())
        try {
            val created = CinlumEngine(data.absolutePath).use { engine ->
                assertEquals("Default", engine.activeProfile().name)
                assertTrue(engine.listServers().isEmpty())
                engine.createProfile("Simulator viewer", null, null, null).id
            }
            CinlumEngine(data.absolutePath).use { engine ->
                assertTrue(engine.listProfiles().any { it.id == created })
                engine.switchProfileAuthenticated(created, null)
                assertEquals("Simulator viewer", engine.activeProfile().name)
                assertTrue(engine.listServers().isEmpty())
                assertTrue(engine.getCachedHome().isEmpty())
            }
        } finally {
            data.deleteRecursively()
        }
    }
}
