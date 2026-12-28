package com.cinlum.android

import com.sun.net.httpserver.HttpServer
import java.io.IOException
import java.net.InetSocketAddress
import java.util.concurrent.ConcurrentLinkedQueue
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.Request
import org.junit.Assert.*
import org.junit.Test
import uniffi.cinlum_core.KeyValue
import uniffi.cinlum_core.MediaStream
import uniffi.cinlum_core.PlaybackSessionInfo
import uniffi.cinlum_core.ServerType
import uniffi.cinlum_core.StreamKind

class PlaybackHttpTest {
    private val stream = "https://Media.example.invalid:443/proxy/movie"
    private val playlist = "https://media.example.invalid/proxy/master.m3u8"
    private val cdn = "https://cdn.example.invalid/part.ts?signature=independent"
    private val subtitle = "https://media.example.invalid/proxy/captions.vtt"
    private val name = "X-Plex-Token"
    private val policy = PlaybackHeaders(stream, mapOf(name to "fixture"), listOf(subtitle))

    private fun exchange(target: String, initial: String = target): Request {
        val request = Request.Builder().url(target).header("Range", "bytes=10-")
            .header("x-plex-token", "stale").build()
        return policy.forExchange(initial.toHttpUrl(), request).also {
            assertEquals("bytes=10-", it.header("Range"))
            assertEquals(request.url, it.url)
        }
    }

    @Test fun directAndHlsRequestsUseTheOriginalOrigin() {
        val base = playlist.substringBeforeLast('/')
        for (target in listOf(stream, playlist, "$base/child.m3u8", "$base/segment.ts", "$base/key")) {
            assertEquals(listOf("fixture"), exchange(target).headers(name))
        }
        for (target in listOf(cdn, "https://media.example.invalid:444/file", "http://media.example.invalid/file")) {
            assertNull(exchange(target).header(name))
        }
    }

    @Test fun eachRedirectHopIsScopedAndSidecarsRemainIndependent() {
        assertEquals("fixture", exchange(playlist, stream).header(name))
        assertNull(exchange(cdn, playlist).header(name))
        assertNull(exchange(playlist, cdn).header(name))
        assertNull(exchange(subtitle).header(name))
        assertNull(exchange(playlist, subtitle).header(name))
        assertNull(exchange(subtitle, stream).header(name))
        assertThrows(IOException::class.java) { exchange("$cdn&ApiKey=fixture", playlist) }
        assertThrows(IOException::class.java) { exchange("$cdn&X-Plex-Token=%66ixture") }
    }

    @Test fun jellyfinAndEmbySupportLocalHttpAndEffectivePorts() {
        val base = "http://[::1]:8096/proxy/"
        val key = "X-Emby-Token"
        val local = PlaybackHeaders(base, mapOf(key to "local"), emptyList())
        fun header(url: String) = local.forExchange(base.toHttpUrl(), Request.Builder().url(url).build()).header(key)
        assertEquals("local", header(base + "segment"))
        assertNull(header("http://[::1]/segment"))
        assertNull(header("https://[::1]:8096/segment"))
    }

    @Test fun recoveredFileAndOriginalPlexTranscoderHaveSeparateRequestScopes() {
        val hls = "https://transcode.example.invalid/master.m3u8?X-Plex-Token=fixture"
        val session = PlaybackSessionInfo(stream, hls, null, true, false, listOf(KeyValue(name, "fixture")),
            "1", emptyList(), emptyList(), emptyList(), emptyList(), 0, null, null, null)
        val file = session.playbackHttpClient().networkInterceptors.single() as PlaybackHeaders
        val fallback = session.playbackHttpClient(plexFallback = true).networkInterceptors.single() as PlaybackHeaders
        fun PlaybackHeaders.request(url: String, start: String = url) =
            forExchange(start.toHttpUrl(), Request.Builder().url(url).build()).header(name)
        assertThrows(IOException::class.java) { file.request(hls) }
        assertEquals("fixture", fallback.request(hls))
        assertEquals("fixture", fallback.request("https://transcode.example.invalid/segment.ts"))
        assertNull(fallback.request(stream))
        assertNull(fallback.request(cdn, hls))
        val caption = "$subtitle?X-Plex-Token=fixture"
        val captions = PlaybackHeaders(hls, mapOf(name to "fixture"), listOf(caption), stream)
        assertNull(captions.request(caption))
        assertThrows(IOException::class.java) { captions.request(caption, hls) }
        assertThrows(IOException::class.java) { captions.request("$cdn&X-Plex-Token=fixture") }
    }

    @Test fun reloadedSidecarsKeepThePlayingRouteAndDoNotInheritItsHeaders() {
        val hls = "https://transcode.example.invalid/master.m3u8"
        val session = PlaybackSessionInfo(stream, hls, null, true, false, listOf(KeyValue(name, "fixture")),
            "1", emptyList(), emptyList(), emptyList(), emptyList(), 0, null, null, null)
        val url = "$subtitle?X-Plex-Token=fixture"
        val track = MediaStream("sub", 1, StreamKind.SUBTITLE, "vtt", "New", null, null,
            false, false, false, true, url, null, null, null, null)
        val refreshed = session.copy(streamUrl = cdn, headers = listOf(KeyValue(name, "new")),
            subtitleStreams = listOf(track))
        for (fallback in listOf(false, true)) {
            val (updated, client) = session.reloadSubtitles(refreshed, fallback)
            assertEquals(session.copy(subtitleStreams = listOf(track)), updated)
            val scoped = client.networkInterceptors.single() as PlaybackHeaders
            fun header(target: String) = scoped.forExchange(target.toHttpUrl(),
                Request.Builder().url(target).build()).header(name)
            assertEquals("fixture", header(if (fallback) hls else stream))
            assertNull(header(url))
            assertNull(header(cdn))
        }
    }

    @Test fun actualPlexRetryScopesRequestsToTheTranscoder() {
        val file = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val transcoder = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val direct = "http://127.0.0.1:${file.address.port}/file"
        val root = "http://127.0.0.1:${transcoder.address.port}"
        val caption = "$root/caption.vtt"
        val track = MediaStream("sub", 1, StreamKind.SUBTITLE, "vtt", "Caption", null, null,
            false, false, false, true, caption, null, null, null, null)
        val session = PlaybackSessionInfo(direct, "$root/master.m3u8", null, true, false,
            listOf(KeyValue(name, "fixture")), "1", emptyList(), listOf(track), emptyList(),
            emptyList(), 0, null, null, null)
        val observed = ConcurrentLinkedQueue<Pair<String, String?>>()
        try {
            for (server in listOf(file, transcoder)) {
                server.createContext("/") { exchange ->
                    exchange.use {
                        observed.add(it.requestURI.path to it.requestHeaders.getFirst(name))
                        it.sendResponseHeaders(204, -1)
                    }
                }
                server.start()
            }
            val sources = playbackSources(session, ServerType.PLEX, { url, position, client ->
                assertEquals(42L, position)
                for (target in listOf(url, direct, caption)) {
                    client.newCall(Request.Builder().url(target).build()).execute().use { assertEquals(204, it.code) }
                }
            }, {}, {})
            assertTrue(sources.recover(42))
            assertEquals(listOf("/master.m3u8" to "fixture", "/file" to null, "/caption.vtt" to null), observed.toList())
        } finally {
            file.stop(0)
            transcoder.stop(0)
        }
    }

    @Test fun playbackFollowsPlaylistRedirectsAndPreservesByteRanges() {
        val provider = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val media = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val url = "http://127.0.0.1:${provider.address.port}/stream"
        val observations = ConcurrentLinkedQueue<Pair<String?, String?>>()
        try {
            provider.createContext("/stream") { exchange ->
                exchange.use {
                    observations.add(it.requestHeaders.getFirst(name) to it.requestHeaders.getFirst("Range"))
                    it.responseHeaders.add("Location", "http://127.0.0.1:${media.address.port}/segment")
                    it.sendResponseHeaders(302, -1)
                }
            }
            media.createContext("/segment") { exchange ->
                exchange.use {
                    observations.add(it.requestHeaders.getFirst(name) to it.requestHeaders.getFirst("Range"))
                    it.responseHeaders.add("Content-Range", "bytes 2-4/5")
                    it.sendResponseHeaders(206, 3)
                    it.responseBody.write("abc".toByteArray())
                }
            }
            provider.start()
            media.start()
            val session = PlaybackSessionInfo(url, null, null, true, false, listOf(KeyValue(name, "fixture")),
                "1", emptyList(), emptyList(), emptyList(), emptyList(), 0, null, null, null)
            val request = Request.Builder().url(url).header("Range", "bytes=2-4").build()
            session.playbackHttpClient().newCall(request).execute().use {
                assertEquals(206, it.code)
                assertEquals("abc", it.body.string())
            }
            assertEquals(listOf("fixture" to "bytes=2-4", null to "bytes=2-4"), observations.toList())
        } finally {
            provider.stop(0)
            media.stop(0)
        }
    }

    @Test fun onlyOnlineSessionsInstallTheirOwnPerExchangePolicy() {
        val session = PlaybackSessionInfo(stream, playlist, null, true, false, listOf(KeyValue(name, "fixture")),
            "1", emptyList(), emptyList(), emptyList(), emptyList(), 0, null, null, null)
        val client = session.playbackHttpClient()
        assertTrue(client.networkInterceptors.single() is PlaybackHeaders)
        assertFalse(client.followSslRedirects)
        val next = session.copy(headers = listOf(KeyValue(name, "next"))).playbackHttpClient()
        val request = Request.Builder().url(playlist).build()
        for ((transport, expected) in listOf(client to "fixture", next to "next")) {
            val scoped = transport.networkInterceptors.single() as PlaybackHeaders
            assertEquals(expected, scoped.forExchange(request.url, request).header(name))
        }
        assertTrue(session.copy(isOffline = true).playbackHttpClient().networkInterceptors.isEmpty())
        assertTrue(session.copy(headers = emptyList()).playbackHttpClient().networkInterceptors.isEmpty())
        val invalid = PlaybackHeaders("file:///movie", mapOf(name to "fixture"), emptyList())
        assertNull(invalid.forExchange(stream.toHttpUrl(), Request.Builder().url(stream).build()).header(name))
    }
}
