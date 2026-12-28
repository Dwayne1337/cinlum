package com.cinlum.android

import java.io.IOException
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import uniffi.cinlum_core.PlaybackSessionInfo

private val playbackTransport by lazy {
    OkHttpClient.Builder().followSslRedirects(false).build()
}

internal fun PlaybackSessionInfo.reloadSubtitles(
    refreshed: PlaybackSessionInfo, plexFallback: Boolean
): Pair<PlaybackSessionInfo, OkHttpClient> {
    val updated = copy(subtitleStreams = refreshed.subtitleStreams)
    return updated to updated.playbackHttpClient(plexFallback)
}

internal fun PlaybackSessionInfo.playbackHttpClient(plexFallback: Boolean = false): OkHttpClient {
    if (isOffline || headers.isEmpty()) return playbackTransport
    // Only the two session roots constructed by core are trusted. A recovered
    // file may use a different server route than the original Plex transcoder.
    // Scope requests to the active source, never to a playlist-supplied URL.
    val root = if (plexFallback) requireNotNull(hlsStreamUrl) else streamUrl
    val policy = PlaybackHeaders(
        root, headers.associate { it.key to it.value }, subtitleStreams.mapNotNull { it.externalUrl },
        streamUrl
    )
    return playbackTransport.newBuilder().addNetworkInterceptor(policy).build()
}

// A network interceptor runs for each HTTP exchange, including redirect hops.
// Keep session headers out of Media3's DataSpec and OkHttp's original request.
internal class PlaybackHeaders(
    streamUrl: String,
    private val headers: Map<String, String>,
    subtitles: List<String>,
    directUrl: String = streamUrl
) : Interceptor {
    private val origin = streamUrl.toHttpUrlOrNull()
    private val direct = directUrl.toHttpUrlOrNull()
    private val sidecars = subtitles.mapNotNull { it.toHttpUrlOrNull() }.toSet()
    private val tokens = headers.filterKeys {
        it.equals("X-Plex-Token", ignoreCase = true) || it.equals("X-Emby-Token", ignoreCase = true)
    }.values.filter { it.isNotEmpty() }.toSet()

    private fun isProvider(url: HttpUrl, origin: HttpUrl? = this.origin) = origin != null &&
        url.scheme == origin.scheme && url.host == origin.host && url.port == origin.port

    override fun intercept(chain: Interceptor.Chain): Response =
        chain.proceed(forExchange(chain.call().request().url, chain.request()))

    internal fun forExchange(initial: HttpUrl, request: Request): Request {
        val target = request.url
        val provider = isProvider(target)
        // Provider stream URLs can also carry a token in the query. Reject a
        // copied credential without rewriting independent, signed CDN URLs.
        // Generated captions stay on the file route when HLS starts. Permit
        // their exact URL there without extending header or redirect authority.
        val directCaption = target == initial && initial in sidecars && isProvider(target, direct)
        if (!provider && !directCaption && (0 until target.querySize).any { target.queryParameterValue(it) in tokens }) {
            throw IOException("Playback URL carries a provider credential outside its origin")
        }
        val send = provider && isProvider(initial) && initial !in sidecars && target !in sidecars
        return request.newBuilder().apply {
            for ((name, value) in headers) {
                if (send) header(name, value) else removeHeader(name)
            }
        }.build()
    }
}
