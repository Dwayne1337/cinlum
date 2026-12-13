package com.cinlum.android

import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.cinlum_core.*

class EngineTest {
    @get:Rule val folder = TemporaryFolder()

    // Two providers with the same library id, different movies and independent accounts.
    private fun fixture(name: String) = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        createContext("/") { exchange ->
            val movie = """{"Id":"1","Name":"Film $name","Type":"Movie","ProductionYear":2026}"""
            val body = when (exchange.requestURI.path) {
                "/Users/AuthenticateByName" -> """{"User":{"Id":"me"},"ServerId":"$name","AccessToken":"test"}"""
                "/System/Info/Public" -> """{"ServerName":"$name"}"""
                "/Users/me/Views" -> """{"Items":[{"Id":"lib","Name":"Movies","CollectionType":"movies"}]}"""
                "/Users/me/Items/Resume", "/Users/me/Items" -> """{"Items":[$movie],"TotalRecordCount":1}"""
                "/Users/me/Items/1" -> movie
                "/Users/me/Items/Latest" -> "[$movie]"
                else -> """{"Items":[]}"""
            }.toByteArray()
            exchange.sendResponseHeaders(200, body.size.toLong())
            exchange.responseBody.use { it.write(body) }
        }
        start()
    }

    @Test fun rejectedCredentialsAreNotAnOfflineServer() = runBlocking {
        val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
            createContext("/") { exchange ->
                exchange.sendResponseHeaders(401, -1)
                exchange.close()
            }
            start()
        }
        try {
            CinlumEngine(folder.root.absolutePath).use { engine ->
                for (provider in listOf(ServerType.EMBY, ServerType.JELLYFIN)) {
                    try {
                        engine.connectJellyfinOrEmby("http://127.0.0.1:" + server.address.port, "guest", "", provider)
                        fail("Rejected credentials must not add a server")
                    } catch (e: CinlumException.Auth) {
                        assertTrue(engine.listServers().isEmpty())
                    }
                }
            }
        } finally {
            server.stop(0)
        }
    }

    @Test fun partialSearchDoesNotClaimThereWereNoMatches() {
        assertNull(searchMessage(true, emptyList()))
        assertEquals("No results found.", searchMessage(false, emptyList()))
        for (hasResults in listOf(true, false)) {
            assertEquals("Couldn't search Cinema, Family", searchMessage(hasResults, listOf("Cinema", "Family")))
        }
    }

    @Test fun mergedHomeAndProfileIsolation() = runBlocking {
        val jellyfin = fixture("Cinema")
        val emby = fixture("Family")
        try {
            CinlumEngine(folder.root.absolutePath).use { engine ->
                val initial = engine.activeProfile()
                assertEquals("Default", initial.name)
                suspend fun connect(server: HttpServer, type: ServerType) =
                    engine.connectJellyfinOrEmby("http://127.0.0.1:" + server.address.port, "user", "", type)
                val first = connect(jellyfin, ServerType.JELLYFIN)
                val second = connect(emby, ServerType.EMBY)
                assertFalse(first.hasControls)
                assertFalse(second.hasControls)
                assertFalse(first.copy(serverType = ServerType.PLEX, isOwned = false).hasControls)
                assertTrue(first.copy(serverType = ServerType.PLEX, isOwned = true).hasControls)
                val caller = Thread.currentThread()
                val homes = engine.listServers().map { server ->
                    nativeCall {
                        assertNotSame(caller, Thread.currentThread())
                        engine.getServerHome(server.id)
                    }
                }
                assertSame(caller, Thread.currentThread())
                assertEquals(setOf("Cinema", "Family"), homes.flatMap { it.libraries }.map { it.serverName }.toSet())
                val merged = engine.mergeHomeHubs(homes.flatMap { it.hubs })
                val titles = merged.flatMap { it.items }.map { it.title }.toSet()
                assertEquals(setOf("Film Cinema", "Film Family"), titles)
                val page = nativeCall {
                    assertNotSame(caller, Thread.currentThread())
                    engine.getLibraryPage(LibraryQuery(first.id, "lib", "title", false, false,
                        false, null, null, null, false, null, 0, 60))
                }
                assertSame(caller, Thread.currentThread())
                assertEquals("Film Cinema", page.items.single().title)
                assertFalse(page.hasMore(0))
                assertTrue(page.copy(totalCount = 2).hasMore(0))
                assertFalse(page.copy(items = emptyList(), totalCount = 2).hasMore(0))
                assertEquals(2, engine.searchAllServers("Film").movies.size)
                assertEquals("Film Cinema", engine.getMediaDetail(first.id, "1").item.title)

                for ((server, provider) in listOf(first to jellyfin, second to emby)) {
                    val updates = AtomicInteger()
                    provider.createContext("/Sessions/Playing/Progress") { exchange ->
                        updates.incrementAndGet()
                        exchange.sendResponseHeaders(204, -1)
                        exchange.close()
                    }
                    val session = engine.startPlaybackSession(server.id, "1", null, TranscodeQuality.ORIGINAL)
                    val owner = requireNotNull(session.progressOwner)
                    assertEquals(initial.id, owner.profileId)
                    assertEquals(server.id, owner.serverId)
                    assertTrue(owner.account.isNotBlank())
                    nativeCall { engine.reportPlaybackProgress(owner, "1", 1000L, 8000L, "paused") }
                    assertEquals(1, updates.get())
                    assertTrue(session.streamUrl.startsWith(server.baseUrl + "/Videos/1/stream?"))
                    assertTrue(session.hlsStreamUrl.orEmpty().startsWith(server.baseUrl + "/Videos/1/master.m3u8?"))
                    assertTrue(session.headers.any { it.key == "X-Emby-Token" && it.value == "test" })
                }

                val other = engine.createProfile("Guest", null, null, null)
                engine.switchProfileAuthenticated(other.id, null)
                assertTrue(engine.listServers().isEmpty())
                assertTrue(engine.getCachedHome().isEmpty())
                engine.switchProfileAuthenticated(initial.id, null)
                assertEquals(2, engine.getCachedHome().size)
                engine.removeServer(second.id)
                assertEquals(first.id, engine.listServers().single().id)
            }
        } finally {
            jellyfin.stop(0)
            emby.stop(0)
        }
    }
}
