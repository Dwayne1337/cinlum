package com.cinlum.android

import android.graphics.Bitmap
import android.net.Uri
import androidx.compose.ui.graphics.toPixelMap
import java.io.ByteArrayOutputStream
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.lifecycle.ViewModelProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.cinlum_core.*
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketException
import java.util.UUID
import kotlin.concurrent.thread

@RunWith(AndroidJUnit4::class)
class PlexBrowsingTest {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private fun waitFor(label: String) {
        compose.waitUntil(20_000) { compose.onAllNodesWithText(label).fetchSemanticsNodes().isNotEmpty() }
    }

    private fun withLibrary(test: (LibraryModel, String) -> Unit) {
        waitFor("Welcome to Cinlum")
        val model = compose.runOnUiThread { ViewModelProvider(compose.activity)[LibraryModel::class.java] }
        val engine = model.engine
        val id = UUID.randomUUID().toString()
        PlexFixture(id).use { server ->
            engine.addManualServer(ServerConnection(id, "Test Plex", ServerType.PLEX, server.url, emptyList(),
                "fixture-token", null, id, true, true, engine.activeProfile().id))
            try {
                test(model, id)
            } finally {
                compose.runOnIdle { model.navigation.clear() }
                engine.removeServer(id)
            }
        }
    }

    @Test fun episodeSynopsisAndBothParentLinks() = withLibrary { model, id ->
        compose.runOnUiThread { model.navigation.add(Page.Details(id, "10")) }
        waitFor("S6 – E10 ›")
        val list = compose.onAllNodes(hasScrollToIndexAction()).onFirst()
        list.performScrollToNode(hasText("Read more"))
        compose.onNodeWithText("One. Two!").assertIsDisplayed()
        compose.onNodeWithText("One. Two! Three.").assertDoesNotExist()
        compose.onNodeWithText("Read more").performClick()
        compose.onNodeWithText("One. Two! Three.").assertIsDisplayed()
        compose.onNodeWithText("Read less").performClick()
        list.performScrollToIndex(0)
        compose.onNodeWithText("Dexter ›").performClick()
        waitFor("Dexter")
        waitFor("S6 E10")
        list.performScrollToNode(hasText("Season details ›"))
        compose.onNodeWithText("Season details ›").performClick()
        waitFor("Season 6")
        list.performScrollToNode(hasText("E10 · A new case"))
        compose.onNodeWithText("E10 · A new case").performClick()
        waitFor("S6 – E10 ›")
        compose.onNodeWithText("S6 – E10 ›").performClick()
        waitFor("Season 6")
        list.performScrollToNode(hasText("E11 · The next case"))
        compose.onNodeWithText("E11 · The next case").assertIsDisplayed()
    }

    @Test fun showKeepsArtworkClearAndSwitchesEpisodesInline() = withLibrary { model, id ->
        compose.runOnUiThread { model.navigation.add(Page.Details(id, "1")) }
        waitFor("Dexter")
        val artwork = compose.onNodeWithTag("detail.artwork")
        // The last fifth of the white fixture used to be hidden by the shade.
        compose.waitUntil(15_000) {
            val pixels = artwork.captureToImage().toPixelMap()
            pixels[pixels.width / 2, pixels.height * 4 / 5].green > 0.95f
        }
        val image = artwork.fetchSemanticsNode().boundsInRoot
        assertTrue(compose.onNodeWithText("Dexter").fetchSemanticsNode().boundsInRoot.top >= image.bottom)
        val pixels = artwork.captureToImage().toPixelMap()
        assertTrue(pixels[pixels.width / 2, pixels.height - 2].green < 0.2f)
        waitFor("S6 E10")
        val list = compose.onAllNodes(hasScrollToIndexAction()).onFirst()
        list.performScrollToNode(hasTestTag("detail.seasons"))
        // Anchor the chips above the changing episode list, including while it loads.
        list.performScrollToIndex(2)
        compose.onNodeWithText("Season 6").performScrollTo().assertIsSelected()
        compose.onNodeWithText("Specials").performScrollTo().performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Specials").assertIsSelected()
        waitFor("No episodes in this season.")
        compose.onNodeWithText("Season 6").performClick()
        waitFor("E10 · A new case")
        list.performScrollToNode(hasText("E10 · A new case"))
        compose.onNodeWithText("E10 · A new case").assertIsDisplayed()
    }

    @Test fun homeStartsWithShelvesAndKeepsRecommendationsInDiscovery() = withLibrary { model, _ ->
        compose.runOnUiThread { model.reload() }
        waitFor("Dexter")
        compose.onNodeWithText("Series").assertIsDisplayed()
        compose.onNodeWithText("Dexter").assertIsDisplayed()
        compose.onNodeWithText("Details").assertDoesNotExist()
        val state = compose.runOnIdle { requireNotNull(model.library) }
        val settings = compose.runOnIdle { requireNotNull(model.settings) }
        val rows = state.visibleCatalog(settings).hubs
        val hidden = settings.copy(hiddenHomeSections = rows.map { it.id })
        assertTrue(state.visibleCatalog(hidden).hubs.isEmpty())
        compose.runOnUiThread { model.navigation.add(Page.Discover) }
        waitFor("Details")
        compose.onNodeWithTag("discover.featured").performTouchInput { swipeLeft() }
        waitFor("32 min left")
        compose.onNodeWithText("32 min left").assertIsDisplayed()
        compose.onNodeWithTag("discover.details").performClick()
        waitFor("S6 – E10 ›")
    }

    @Test fun automaticPagingBeyond120AndUnwatchedReset() = withLibrary { model, id ->
        val section = LibrarySection("2", id, "Test Plex", ServerType.PLEX, "Movies", LibraryKind.MOVIES, 137, null)
        val library = Page.Library(section)
        compose.runOnUiThread { model.navigation.add(library) }
        val grid = compose.onAllNodes(hasScrollToIndexAction()).onFirst()
        for (size in listOf(60, 120, 137)) {
            compose.waitUntil(15_000) { compose.runOnUiThread { library.media.size >= size } }
            grid.performScrollToIndex(size)
        }
        compose.onNodeWithText("Movie 137").assertIsDisplayed()
        compose.runOnIdle { assertFalse(library.more) }
        grid.performScrollToIndex(0)
        compose.onNodeWithText("Favorites").assertDoesNotExist()
        compose.onNodeWithText("Unwatched").performClick()
        waitFor("Unseen")
        compose.runOnIdle {
            assertEquals(1, library.media.size)
            assertFalse(library.more)
        }
        compose.onNodeWithText("Unwatched").performClick()
        waitFor("Movie 1")
    }
}

@RunWith(AndroidJUnit4::class)
class PlexFixtureTest {
    @Test fun cancelledArtworkRequestDoesNotInterruptTheNextRequest() {
        PlexFixture("after-cancel").use { server ->
            val port = Uri.parse(server.url).port
            Socket("127.0.0.1", port).use { client ->
                // Reset the connection without reading the artwork response.
                client.setSoLinger(true, 0)
                client.getOutputStream().write("GET /photo/:/transcode HTTP/1.1\r\n\r\n".toByteArray())
            }
            Socket("127.0.0.1", port).use { client ->
                client.soTimeout = 5000
                client.getOutputStream().write("GET /identity HTTP/1.1\r\n\r\n".toByteArray())
                val response = client.getInputStream().bufferedReader().readText()
                assertEquals("""{"MediaContainer":{"machineIdentifier":"after-cancel"}}""",
                    response.substringAfter("\r\n\r\n"))
            }
        }
    }
}

// Use the real Rust client, including Plex identity checks and pagination.
private class PlexFixture(private val id: String) : AutoCloseable {
    private val listener = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
    val url = "http://127.0.0.1:${listener.localPort}"
    private val show = """{"ratingKey":"1","type":"show","title":"Dexter","childCount":2,
        "year":2006,"rating":8.2,"art":"/library/metadata/1/art/5",
        "Image":[{"type":"backgroundSquare","url":"/library/metadata/1/squareArt/5"}]}"""
    private val season = """{"ratingKey":"6","type":"season","title":"Season 6","parentRatingKey":"1","index":6,"leafCount":2}"""
    private fun episode(n: Int, title: String, offset: Int = 0) = """{"ratingKey":"$n","type":"episode","title":"$title",
        "grandparentRatingKey":"1","grandparentTitle":"Dexter","parentRatingKey":"6","parentTitle":"Season 6",
        "parentIndex":6,"index":$n,"summary":"One. Two! Three.","duration":2940000,"viewOffset":$offset}"""
    private val first = episode(10, "A new case")
    private val next = episode(11, "The next case")

    private fun response(uri: Uri): String {
        var offset = 0
        var total = 0
        val items = when (uri.path) {
            "/identity" -> return """{"MediaContainer":{"machineIdentifier":"$id"}}"""
            "/library/sections" -> return """{"MediaContainer":{"Directory":[{"key":"1","type":"show","title":"Series"}]}}"""
            "/hubs" -> return """{"MediaContainer":{"Hub":[{"hubIdentifier":"popular","title":"Popular",
                "Metadata":[$show,${episode(10, "A new case", 1020000)}]}]}}"""
            "/library/sections/1/recentlyAdded" -> listOf(show, episode(10, "A new case", 1020000))
            "/library/metadata/1" -> listOf(show)
            // Plex counts the navigation directory in size, but not in childCount.
            "/library/metadata/1/children" -> return """{"MediaContainer":{"size":3,
                "Directory":[{"title":"All episodes","key":"/library/metadata/1/allLeaves"}],"Metadata":[
                {"ratingKey":"20","type":"season","title":"Specials","index":0},$season]}}"""
            "/library/metadata/6" -> listOf(season)
            "/library/metadata/20" -> listOf("""{"ratingKey":"20","type":"season","title":"Specials","index":0,"leafCount":0}""")
            "/library/metadata/10" -> listOf(first)
            "/library/metadata/11" -> listOf(next)
            "/library/metadata/6/children" -> listOf(first, next)
            "/library/sections/2/all" -> {
                offset = uri.getQueryParameter("X-Plex-Container-Start")!!.toInt()
                val limit = uri.getQueryParameter("X-Plex-Container-Size")!!.toInt()
                val unseen = uri.getQueryParameter("unwatched") == "1"
                total = if (unseen) 1 else 137
                (offset + 1..minOf(offset + limit, total)).map { n ->
                    val title = if (unseen) "Unseen" else "Movie $n"
                    """{"ratingKey":"$n","type":"movie","title":"$title"}"""
                }
            }
            else -> emptyList()
        }
        return """{"MediaContainer":{"size":${items.size},"offset":$offset,
            "totalSize":${maxOf(total, items.size)},"Metadata":[${items.joinToString()}]}}"""
    }

    private val worker = thread(isDaemon = true) {
        while (!listener.isClosed) {
            val socket = try { listener.accept() } catch (_: SocketException) { break }
            try {
                socket.use(::serve)
            } catch (_: SocketException) {
                // Navigation can cancel an artwork request. Keep serving other clients.
            }
        }
    }

    private fun serve(socket: Socket) {
        socket.soTimeout = 5000
        val input = socket.getInputStream().bufferedReader()
        val target = input.readLine()?.split(" ")?.getOrNull(1) ?: return
        while (!input.readLine().isNullOrEmpty()) Unit
        // Relative request targets can include ':' in a Plex sort or transcode path.
        val uri = Uri.parse(url + target)
        val image = uri.path == "/photo/:/transcode"
        val mime = if (image) "image/png" else "application/json"
        val body = if (image) {
            val square = uri.getQueryParameter("url")?.contains("/squareArt/") == true
            val bitmap = Bitmap.createBitmap(320, if (square) 320 else 180, Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(android.graphics.Color.WHITE)
            ByteArrayOutputStream().apply { bitmap.compress(Bitmap.CompressFormat.PNG, 100, this) }.toByteArray()
        } else response(uri).toByteArray()
        val output = socket.getOutputStream()
        output.write("HTTP/1.1 200 OK\r\nContent-Type: $mime\r\nContent-Length: ${body.size}\r\nConnection: close\r\n\r\n".toByteArray())
        output.write(body)
    }

    override fun close() {
        listener.close()
        worker.join(2000)
    }
}
