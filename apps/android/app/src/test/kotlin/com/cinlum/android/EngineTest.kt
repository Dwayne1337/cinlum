package com.cinlum.android

import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.cinlum_core.*

class EngineTest {
    @get:Rule val folder = TemporaryFolder()

    // Two providers with the same library id, different movies and independent accounts.
    private fun fixture(
        name: String, user: () -> String = { "me" }
    ) = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0).apply {
        createContext("/") { exchange ->
            val movie = """{"Id":"1","Name":"Film $name","Type":"Movie","ProductionYear":2026}"""
            val body = when (exchange.requestURI.path) {
                "/Users/AuthenticateByName" -> """{"User":{"Id":"${user()}"},"ServerId":"$name","AccessToken":"test"}"""
                "/System/Info/Public" -> """{"ServerName":"$name"}"""
                "/Users/me/Views" -> """{"Items":[{"Id":"lib","Name":"Movies","CollectionType":"movies"}]}"""
                "/Users/me/Items/Resume", "/Users/me/Items" -> """{"Items":[$movie],"TotalRecordCount":1}"""
                "/Users/${user()}/Items/1" -> movie
                "/Users/me/Items/Latest" -> "[$movie]"
                else -> """{"Items":[]}"""
            }.toByteArray()
            exchange.sendResponseHeaders(200, body.size.toLong())
            exchange.responseBody.use { it.write(body) }
        }
        start()
    }

    @Test fun blockedRecoveryStillPersistsAnotherServersStopBeforeDelivery() = runBlocking {
        val recovering = fixture("Cinema")
        val playing = fixture("Family")
        val blocked = CompletableDeferred<Unit>()
        val release = CountDownLatch(1)
        val allowReplacement = CountDownLatch(1)
        val requests = ConcurrentLinkedQueue<String>()
        recovering.createContext("/Sessions/Playing/Progress") { exchange ->
            blocked.complete(Unit)
            exchange.sendResponseHeaders(if (release.await(10, TimeUnit.SECONDS)) 204 else 503, -1)
            exchange.close()
        }
        playing.createContext("/Sessions/Playing") { exchange ->
            requests.add(exchange.requestURI.path)
            exchange.sendResponseHeaders(204, -1)
            exchange.close()
        }
        try {
            CinlumEngine(folder.root.absolutePath).use { engine ->
                val scope = CoroutineScope(Dispatchers.IO)
                try {
                    suspend fun connect(server: HttpServer) = engine.connectJellyfinOrEmby(
                        "http://127.0.0.1:" + server.address.port, "user", "", ServerType.JELLYFIN)
                    suspend fun session(server: ServerConnection) =
                        engine.startPlaybackSession(server.id, "1", null, TranscodeQuality.ORIGINAL)
                    val original = requireNotNull(session(connect(recovering)).progressOwner)
                    val other = connect(playing)
                    val owner = requireNotNull(session(other).progressOwner)
                    // Dropping an undelivered report leaves its checkpoint available for replay.
                    engine.stagePlaybackReport(original, "1", 1_000L, 8_000L, "stopped").close()
                    val recovered = CompletableDeferred<Int>()
                    val recovery = WatchHistoryRecovery(scope, { engine.activeProfile().id }, {}) { profileId ->
                        engine.syncOfflineWatchStatesForProfile(profileId).also { recovered.complete(it) }
                    }
                    val caller = Thread.currentThread()
                    val delivering = CompletableDeferred<Unit>()
                    val staged = CompletableDeferred<Unit>()
                    val firstTick = CompletableDeferred<Unit>()
                    val replacing = CompletableDeferred<Unit>()
                    val delivered = Channel<Unit>(2)
                    val writer = ProgressWriter(scope, stage = { update ->
                        assertNotSame(caller, Thread.currentThread())
                        if (update.position == 500L) {
                            replacing.complete(Unit)
                            check(allowReplacement.await(10, TimeUnit.SECONDS))
                        }
                        engine.stagePlaybackReport(update.owner, update.itemId, update.position,
                            update.duration, update.status).also {
                            if (update.status == "stopped") staged.complete(Unit)
                            if (update.position == 400L) firstTick.complete(Unit)
                        }
                    }) { report ->
                        delivering.complete(Unit)
                        engine.deliverPlaybackReport(report)
                        delivered.send(Unit)
                    }
                    withTimeout(5_000) {
                        recovery.request()
                        blocked.await()
                        writer.submit(ProgressUpdate(owner, "1", 2_000L, 8_000L, "paused"))
                        delivering.await()
                        writer.submit(ProgressUpdate(owner, "1", 3_000L, 8_000L, "stopped"))
                        staged.await()
                        // Bypass the writer's in-memory resume overlay and read from core.
                        assertEquals(3_000L, session(other).resumePositionMs)
                        writer.submit(ProgressUpdate(owner, "1", 400L, 8_000L, "playing"))
                        firstTick.await()
                        writer.submit(ProgressUpdate(owner, "1", 500L, 8_000L, "playing"))
                        replacing.await()
                        assertEquals(400L, session(other).resumePositionMs)
                        assertFalse(recovered.isCompleted)
                        assertTrue(requests.isEmpty())
                        release.countDown()
                        assertEquals(1, recovered.await())
                        repeat(2) { delivered.receive() }
                        assertEquals(listOf("/Sessions/Playing/Progress", "/Sessions/Playing/Stopped"),
                            requests.toList())
                        allowReplacement.countDown()
                        delivered.receive()
                        assertEquals(listOf("/Sessions/Playing/Progress", "/Sessions/Playing/Stopped",
                            "/Sessions/Playing/Progress"), requests.toList())
                    }
                } finally {
                    release.countDown()
                    allowReplacement.countDown()
                    scope.coroutineContext.job.cancelAndJoin()
                }
            }
        } finally {
            recovering.stop(0)
            playing.stop(0)
        }
    }

    @Test fun reconnectReplaysFailedStopOnlyForItsProfileAndProviderAccount() = runBlocking {
        val account = AtomicReference("me")
        val server = fixture("Cinema", account::get)
        val requests = ConcurrentLinkedQueue<Pair<String, String>>()
        val stop = "/Sessions/Playing/Stopped"
        val progress = "/Sessions/Playing/Progress"
        server.createContext("/Sessions/Playing") { exchange ->
            val path = exchange.requestURI.path
            requests.add(path to exchange.requestBody.bufferedReader().use { it.readText() })
            exchange.sendResponseHeaders(if (path == stop) 503 else 204, -1)
            exchange.close()
        }
        try {
            CinlumEngine(folder.root.absolutePath).use { engine ->
                val scope = CoroutineScope(Dispatchers.IO)
                val caller = Thread.currentThread()
                val synced = Channel<Int>(1)
                val recovery = WatchHistoryRecovery(scope, { engine.activeProfile().id }, {}) { profileId ->
                    assertNotSame(caller, Thread.currentThread())
                    engine.syncOfflineWatchStatesForProfile(profileId).also { synced.send(it) }
                }
                suspend fun reconnect(): Int {
                    recovery.networkAvailable()
                    return withTimeout(5_000) { synced.receive() }
                }
                suspend fun connect() = engine.connectJellyfinOrEmby(
                    "http://127.0.0.1:" + server.address.port, "user", "", ServerType.JELLYFIN)
                try {
                    val original = engine.activeProfile()
                    val cinema = connect()
                    suspend fun reopen() = engine.startPlaybackSession(cinema.id, "1", null, TranscodeQuality.ORIGINAL)
                    val session = reopen()
                    engine.reportPlaybackProgress(requireNotNull(session.progressOwner), "1", 2_500L, 8_000L, "stopped")
                    assertEquals(stop, requests.single().first)
                    assertTrue(requests.single().second.contains("\"PositionTicks\":25000000"))
                    // The writer is idle, but the server still has the old offset.
                    assertEquals(2_500L, reopen().resumePositionMs)
                    account.set("other")
                    assertEquals(cinema.id, connect().id)
                    assertEquals(0L, reopen().resumePositionMs)
                    assertEquals(0, reconnect())
                    account.set("me")
                    val guest = engine.createProfile("Guest", null, null, null)
                    engine.switchProfileAuthenticated(guest.id, null)
                    assertEquals(cinema.id, connect().id)
                    assertEquals(0L, reopen().resumePositionMs)
                    assertEquals(0, reconnect())
                    assertEquals(stop, requests.single().first)
                    engine.switchProfileAuthenticated(original.id, null)
                    connect()
                    assertEquals(2_500L, reopen().resumePositionMs)
                    assertEquals(1, reconnect())
                    assertEquals(0L, reopen().resumePositionMs)
                    assertEquals(listOf(stop, progress), requests.map { it.first })
                    assertTrue(requests.last().second.contains("\"PositionTicks\":25000000"))
                    assertEquals(0, reconnect())
                    assertEquals(2, requests.size)
                } finally {
                    scope.cancel()
                }
            }
        } finally {
            server.stop(0)
        }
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
                val movie = page.items.single()
                val alternate = movie.copy(serverId = second.id)
                assertEquals(listOf(movie, alternate), librarySuggestions(sequenceOf(movie, movie, alternate)))
                assertEquals(24, librarySuggestions((1..30).asSequence().map { movie.copy(id = it.toString()) }).size)
                assertFalse(page.hasMore(0))
                assertTrue(page.copy(totalCount = 2).hasMore(0))
                assertFalse(page.copy(totalCount = 2).hasMore(1))
                assertFalse(page.copy(items = emptyList(), totalCount = 2).hasMore(0))
                assertTrue(page.copy(totalCount = null).hasMore(30))
                assertFalse(page.copy(items = emptyList(), totalCount = null).hasMore(31))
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
