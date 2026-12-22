package com.cinlum.android

import androidx.activity.compose.setContent
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import kotlinx.coroutines.*
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.cinlum_core.*
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

@RunWith(AndroidJUnit4::class)
class FeatureFlowsTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private fun waitFor(label: String) {
        compose.waitUntil(15000) { compose.onAllNodesWithText(label, substring = true).fetchSemanticsNodes().isNotEmpty() }
    }

    private fun click(label: String) {
        compose.onNode(hasText(label) and hasClickAction()).performClick()
    }

    @Test fun adminActionsRequireConfirmationAndLoadedSharingData() {
        val library = LibrarySection("2", "local", "Test Plex", ServerType.PLEX, "Movies", LibraryKind.MOVIES, 5, null)
        val data = AdminDashboardSnapshot("local", "Test Plex", emptyList(), emptyList(), true,
            emptyList(), listOf(library), emptyList(), false, false, emptyList(), 0, true)
        val requests = mutableListOf<AdminRequest>()
        compose.runOnUiThread { compose.activity.setContent { AdminPanel(data, {}) { requests.add(it) } } }
        click("Users")
        compose.onNodeWithText("Create managed user").assertDoesNotExist()
        click("Libraries")
        click("Empty trash")
        compose.onNodeWithText("Permanently empty trash in Movies?").assertIsDisplayed()
        click("Cancel")
        compose.runOnIdle { assertTrue(requests.isEmpty()) }
        click("Optimize database")
        click("Confirm")
        compose.runOnIdle { assertEquals("Optimize database on Test Plex?", requests.single().question) }
    }

    @Test fun destinationsAndEmptyStates() {
        waitFor("Welcome to Cinlum")
        click("Watchlist")
        waitFor("Sign in to see your watchlist")
        click("Library")
        for ((title, message) in listOf("Downloads" to "No downloads yet", "Live TV" to "No channels available.",
            "Catalogs & requests" to "Connect Plex",
            "Playlists" to "Nothing here yet.", "Watch Together" to "Create room",
            "Services" to "Enable remote")) {
            // Library shortcuts can be below the fold on a phone.
            val destination = hasText(title) and hasClickAction()
            compose.onNode(hasScrollToIndexAction()).performScrollToNode(destination)
            compose.onNode(destination).assertIsDisplayed().performClick()
            waitFor(message)
            if (title == "Live TV") {
                click("Favorites")
                waitFor("No favorite channels.")
                click("DVR")
                waitFor("No scheduled recordings.")
            }
            if (title == "Watch Together") compose.onNodeWithText("Join room").assertIsNotEnabled()
            compose.onNodeWithContentDescription("Back").performClick()
        }
    }

    @Test fun companionPairingAndCommandDelivery() = runBlocking {
        val engine = (compose.activity.application as CinlumApplication).engine
        val port = ServerSocket(0).use { it.localPort.toUShort() }
        val code = requireNotNull(engine.configureCompanionRemote(true, port))
        val hello = CountDownLatch(1)
        val client = OkHttpClient()
        val socket = client.newWebSocket(Request.Builder().url("ws://127.0.0.1:$port").build(),
            object : WebSocketListener() {
                override fun onMessage(webSocket: WebSocket, text: String) {
                    if ("hello" in text) hello.countDown()
                }
            })
        try {
            assertTrue(hello.await(5, TimeUnit.SECONDS))
            socket.send("""{"pair":"$code"}""")
            socket.send("""{"command":"invalid"}""")
            socket.send("""{"command":"seek_forward"}""")
            val commands = mutableListOf<String>()
            withTimeout(5000) {
                while (commands.isEmpty()) { delay(25); commands += engine.drainRemoteCommands() }
            }
            assertEquals(listOf("seek_forward"), commands)
        } finally {
            socket.cancel()
            engine.configureCompanionRemote(false, port)
            client.dispatcher.executorService.shutdown()
        }
    }

    @Test fun musicServiceAdvancesAndKeepsTheQueueWhileBrowsing() {
        val app = compose.activity.application as CinlumApplication
        val engine = app.engine
        val profile = engine.activeProfile()
        val id = UUID.randomUUID().toString()
        JellyfinFixture().use { fixture ->
            val server = ServerConnection(id, "Test audio", ServerType.JELLYFIN,
                fixture.url, emptyList(), "fixture-token", "user", id, true, true, profile.id)
            engine.addManualServer(server)
            try {
                val item = runBlocking { engine.getMediaDetail(id, "song").item }
                val start = Page.Play(item, queue = listOf(item))
                compose.runOnUiThread { app.music.start(start, profile.id) }
                waitFor("Fixture song")
                compose.waitUntil(10000) { app.music.playing && app.music.lyrics.isNotEmpty() }
                click("Library")
                compose.waitUntil(10000) { app.music.current !== start && app.music.playing }
                assertTrue(app.music.upcoming.isEmpty())
                click("Fixture song")
                waitFor("Now playing")
                waitFor("Second line")
                click("Stop")
                compose.waitUntil(5000) { app.music.current == null }
            } finally {
                compose.runOnUiThread { app.music.stop() }
                engine.removeServer(id)
            }
        }
    }

    @Test fun seerrRequiresExplicitConsentAndSendsSelectedSeasons() = runBlocking {
        val context = compose.activity.application as CinlumApplication
        context.engine
        val dir = File(context.cacheDir, "seerr-" + UUID.randomUUID())
        check(dir.mkdirs())
        try {
            JellyfinFixture().use { fixture ->
                CinlumEngine(dir.absolutePath).use { engine ->
                    val base = engine.getSettings().copy(seerrUrl = fixture.url, seerrApiKey = "test-key")
                    engine.saveSettings(base)
                    assertTrue(runCatching { engine.searchCatalog("Test") }.isFailure)
                    val allowed = base.copy(seerrHttpAllowedUrl = fixture.url)
                    engine.saveSettings(allowed)
                    val match = engine.searchCatalog("Test").single()
                    assertEquals("Fixture show", match.title)
                    val selection = SeerrRequestPayload(123, MediaType.SHOW, true, listOf(1, 3), 9, 2, "/tv")
                    engine.requestOnSeerrIfCurrent(engine.activeProfile().id, selection, allowed)
                    val posted = org.json.JSONObject(fixture.request)
                    assertEquals("[1,3]", posted.getJSONArray("seasons").toString())
                    assertEquals(9, posted.getInt("serverId"))
                    assertTrue(posted.getBoolean("is4k"))
                    val exported = engine.exportSettingsJson()
                    assertFalse(exported.contains("test-key"))
                    assertFalse(exported.contains(fixture.url))
                    engine.saveSettings(base)
                    assertTrue(runCatching {
                        engine.requestOnSeerrIfCurrent(engine.activeProfile().id, selection, allowed)
                    }.isFailure)
                }
            }
        } finally { dir.deleteRecursively() }
    }

    @Test fun realNativeDownloadsPlaybackLyricsAndProfileIsolation() = runBlocking {
        val context = compose.activity.application as CinlumApplication
        context.engine
        val dir = File(context.cacheDir, "features-" + UUID.randomUUID())
        check(dir.mkdirs())
        try {
            JellyfinFixture().use { fixture ->
                CinlumEngine(dir.absolutePath).use { engine ->
                    val profile = engine.activeProfile()
                    val server = ServerConnection("fixture", "Test library", ServerType.JELLYFIN,
                        fixture.url, emptyList(), "fixture-token", "user", "fixture", true, true, profile.id)
                    engine.addManualServer(server)
                    val channel = engine.getLiveTvLineup().channels.single()
                    assertEquals("Fixture news", channel.currentProgram?.title)
                    val item = engine.getMediaDetail(server.id, "song").item
                    assertEquals(MediaType.TRACK, item.mediaType)
                    assertEquals(1200L, engine.getTrackLyrics(server.id, item.id).single().timestampMs)
                    val source = engine.startPlaybackSession(server.id, item.id, null, TranscodeQuality.ORIGINAL)
                    assertTrue(source.musicQuality(server.serverType, AudioQualityPreset.KBPS192)
                        .streamUrl.contains("MaxStreamingBitrate=192000"))
                    val queued = engine.enqueueDownloadForProfile(profile.id, item, null)
                    val completed = withTimeout(15000) {
                        var row = queued
                        while (row.status == DownloadStatus.QUEUED || row.status == DownloadStatus.DOWNLOADING) {
                            delay(100)
                            row = engine.listDownloads().single()
                        }
                        row
                    }
                    assertEquals(DownloadStatus.COMPLETED, completed.status)
                    fixture.close()
                    val offline = engine.offlineSession(completed)
                    assertTrue(offline.isOffline)
                    assertTrue(offline.headers.isEmpty())
                    assertArrayEquals(fixture.audio, File(java.net.URI(offline.streamUrl)).readBytes())
                    val ready = CountDownLatch(1)
                    lateinit var player: androidx.media3.exoplayer.ExoPlayer
                    compose.runOnUiThread {
                        player = androidx.media3.exoplayer.ExoPlayer.Builder(context).build()
                        player.addListener(object : androidx.media3.common.Player.Listener {
                            override fun onPlaybackStateChanged(playbackState: Int) {
                                if (playbackState == androidx.media3.common.Player.STATE_READY) ready.countDown()
                            }
                        })
                        player.setMediaItem(offline.playerItem(offline.streamUrl))
                        player.prepare()
                        player.play()
                    }
                    try {
                        assertTrue("Media3 must decode the offline file", ready.await(10, TimeUnit.SECONDS))
                        compose.waitUntil(5000) { compose.runOnUiThread { player.currentPosition > 100 } }
                    } finally { compose.runOnUiThread { player.release() } }
                    val other = engine.createProfile("Second", null, null, null)
                    engine.switchProfileAuthenticated(other.id, null)
                    assertTrue(engine.listDownloads().isEmpty())
                    assertTrue(runCatching { engine.offlineSession(completed) }.isFailure)
                    engine.switchProfileAuthenticated(profile.id, null)
                    engine.deleteDownload(completed.id)
                    assertTrue(engine.listDownloads().isEmpty())
                }
            }
        } finally { dir.deleteRecursively() }
    }
}

// Exercise the APK's actual Rust HTTP client and SQLite store with a loopback-only provider.
private class JellyfinFixture : AutoCloseable {
    private val listener = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
    val url = "http://127.0.0.1:${listener.localPort}"
    @Volatile var request = ""
    val audio = ByteBuffer.allocate(32044).order(ByteOrder.LITTLE_ENDIAN).apply {
        put("RIFF".toByteArray()); putInt(32036); put("WAVEfmt ".toByteArray()); putInt(16)
        putShort(1); putShort(1); putInt(8000); putInt(16000); putShort(2); putShort(16)
        put("data".toByteArray()); putInt(32000)
    }.array()
    private val worker = thread(isDaemon = true) {
        while (!listener.isClosed) {
            val socket = try { listener.accept() } catch (_: java.net.SocketException) { break }
            socket.use {
                it.soTimeout = 5000
                val input = it.getInputStream().bufferedReader()
                val path = input.readLine()?.split(" ")?.getOrNull(1)?.substringBefore('?') ?: return@use
                val headers = generateSequence { input.readLine() }.takeWhile { it.isNotEmpty() }
                    .associate { h -> h.substringBefore(':').lowercase() to h.substringAfter(':').trim() }
                if (path == "/api/v1/request") {
                    val size = headers.getValue("content-length").toInt()
                    request = buildString { repeat(size) { append(input.read().toChar()) } }
                }
                val data = when (path) {
                    "/api/v1/search" -> """{"results":[{"mediaType":"tv","id":123,"name":"Fixture show"}]}"""
                    "/Users/user/Items/song" -> """{"Id":"song","Name":"Fixture song","Type":"Audio","RunTimeTicks":20000000,"MediaSources":[{"Id":"audio","Container":"wav","Size":32044}]}"""
                    "/Audio/song/Lyrics" -> """{"Lyrics":[{"Start":12000000,"Text":"Second line"}]}"""
                    "/LiveTv/Channels" -> """{"Items":[{"Id":"news","Name":"News","Number":"1","CurrentProgram":{"Id":"now","Name":"Fixture news"}}]}"""
                    "/Users/user/Items/song/SpecialFeatures" -> "[]"
                    else -> """{"Items":[]}"""
                }
                val stream = path == "/Audio/song/universal"
                val body = if (stream) audio else data.toByteArray()
                val type = if (stream) "audio/wav" else "application/json"
                val output = it.getOutputStream()
                val status = if (path == "/api/v1/request") "201 Created" else "200 OK"
                output.write("HTTP/1.1 $status\r\nContent-Type: $type\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n".toByteArray())
                output.write(body)
            }
        }
    }
    override fun close() { listener.close(); worker.join(2000) }
}
