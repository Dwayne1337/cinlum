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

internal fun PlaybackSessionInfo.playbackHttpClient(): OkHttpClient {
    if (isOffline || headers.isEmpty()) return playbackTransport
    // Rust constructs streamUrl from the selected provider route, including for
    // Live TV. Neither a fallback playlist nor its children can grant a new origin.
    val policy = PlaybackHeaders(
        streamUrl, headers.associate { it.key to it.value }, subtitleStreams.mapNotNull { it.externalUrl }
    )
    return playbackTransport.newBuilder().addNetworkInterceptor(policy).build()
}

// A network interceptor runs for each HTTP exchange, including redirect hops.
// Keep session headers out of Media3's DataSpec and OkHttp's original request.
internal class PlaybackHeaders(
    streamUrl: String,
    private val headers: Map<String, String>,
    subtitles: List<String>
) : Interceptor {
    private val origin = streamUrl.toHttpUrlOrNull()
    private val sidecars = subtitles.mapNotNull { it.toHttpUrlOrNull() }.toSet()
    private val tokens = headers.filterKeys {
        it.equals("X-Plex-Token", ignoreCase = true) || it.equals("X-Emby-Token", ignoreCase = true)
    }.values.filter { it.isNotEmpty() }.toSet()

    private fun isProvider(url: HttpUrl) = origin != null &&
        url.scheme == origin.scheme && url.host == origin.host && url.port == origin.port

    override fun intercept(chain: Interceptor.Chain): Response =
        chain.proceed(forExchange(chain.call().request().url, chain.request()))

    internal fun forExchange(initial: HttpUrl, request: Request): Request {
        val target = request.url
        val provider = isProvider(target)
        // Provider stream URLs can also carry a token in the query. Reject a
        // copied credential without rewriting independent, signed CDN URLs.
        if (!provider && (0 until target.querySize).any { target.queryParameterValue(it) in tokens }) {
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
