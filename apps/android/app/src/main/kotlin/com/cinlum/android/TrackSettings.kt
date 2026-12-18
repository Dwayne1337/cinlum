package com.cinlum.android

import android.content.Context
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.media3.common.*
import androidx.media3.exoplayer.*
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.SampleStream
import uniffi.cinlum_core.AppSettings
import uniffi.cinlum_core.PlaybackDefaults
import uniffi.cinlum_core.ScopedTrackPref

// Shift only the chosen renderer's sample timestamps, keeping the video timeline and
// server progress unchanged. Apply the same offset when ExoPlayer replaces a period.
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
private class TimedRenderer(renderer: Renderer, private val delayUs: Long) : ForwardingRenderer(renderer) {
    override fun enable(configuration: RendererConfiguration, formats: Array<out Format>, stream: SampleStream,
        positionUs: Long, joining: Boolean, mayRenderStartOfStream: Boolean, startPositionUs: Long,
        offsetUs: Long, mediaPeriodId: MediaSource.MediaPeriodId) {
        super.enable(configuration, formats, stream, positionUs, joining, mayRenderStartOfStream,
            startPositionUs, offsetUs + delayUs, mediaPeriodId)
    }

    override fun replaceStream(formats: Array<out Format>, stream: SampleStream, startPositionUs: Long,
        offsetUs: Long, mediaPeriodId: MediaSource.MediaPeriodId) {
        super.replaceStream(formats, stream, startPositionUs, offsetUs + delayUs, mediaPeriodId)
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
internal fun timedRenderers(context: Context, defaults: PlaybackDefaults?): RenderersFactory {
    val factory = DefaultRenderersFactory(context)
    if (defaults == null || defaults.audioDelayMs == 0 && defaults.subtitleDelayMs == 0) return factory
    return RenderersFactory { handler, video, audio, text, metadata ->
        factory.createRenderers(handler, video, audio, text, metadata).map { renderer ->
            val delay = when (renderer.trackType) {
                C.TRACK_TYPE_AUDIO -> defaults.audioDelayMs.coerceIn(-5000, 5000)
                C.TRACK_TYPE_TEXT -> defaults.subtitleDelayMs.coerceIn(-10000, 10000)
                else -> 0
            }
            if (delay == 0) renderer else TimedRenderer(renderer, delay * 1000L)
        }.toTypedArray()
    }
}

@Composable
private fun StepSetting(label: String, current: Int, range: IntRange, step: Int, update: (Int) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("$label  $current", Modifier.weight(1f))
        OutlinedButton({ update((current - step).coerceIn(range)) }, enabled = current > range.first) { Text("−") }
        Spacer(Modifier.width(6.dp))
        OutlinedButton({ update((current + step).coerceIn(range)) }, enabled = current < range.last) { Text("+") }
    }
}

@Composable
internal fun TrackSettings(model: LibraryModel, settings: AppSettings) {
    val defaults = settings.playbackDefaults
    Section("Audio and subtitles")
    FilterChip(settings.rememberTracksPerTitle,
        { model.updateSettings { copy(rememberTracksPerTitle = !rememberTracksPerTitle) } },
        { Text("Remember tracks per title") })
    FilterChip(settings.refreshRateMatching,
        { model.updateSettings { copy(refreshRateMatching = !refreshRateMatching) } },
        { Text("Match display refresh rate") })
    Text("Audio track channel limit")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        uniffi.cinlum_core.AudioChannelLimit.entries.forEach { limit ->
            FilterChip(settings.audioChannelLimit == limit, { model.updateSettings { copy(audioChannelLimit = limit) } },
                { Text(when (limit) {
                    uniffi.cinlum_core.AudioChannelLimit.AUTO -> "Auto"
                    uniffi.cinlum_core.AudioChannelLimit.STEREO -> "Stereo"
                    else -> "5.1"
                }) })
        }
    }
    StepSetting("Audio delay (ms)", defaults.audioDelayMs, -5000..5000, 50) {
        model.updateSettings { copy(playbackDefaults = playbackDefaults.copy(audioDelayMs = it)) }
    }
    StepSetting("Subtitle delay (ms)", defaults.subtitleDelayMs, -10000..10000, 100) {
        model.updateSettings { copy(playbackDefaults = playbackDefaults.copy(subtitleDelayMs = it)) }
    }
    Text("Subtitle color")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        mapOf("#FFFFFF" to "White", "#FFFF00" to "Yellow", "#00FFFF" to "Cyan", "#80FF80" to "Green")
            .forEach { (hex, name) ->
                FilterChip(settings.subtitleColorHex.equals(hex, true),
                    { model.updateSettings { copy(subtitleColorHex = hex) } }, { Text(name) })
            }
    }
    StepSetting("Background (%)", (settings.subtitleBgOpacity * 100).toInt(), 0..100, 5) {
        model.updateSettings { copy(subtitleBgOpacity = it / 100.0) }
    }
    StepSetting("Subtitle size", settings.subtitleFontSize, 18..84, 2) {
        model.updateSettings { copy(subtitleFontSize = it) }
    }
    StepSetting("Subtitle position (%)", defaults.subtitlePosition, 0..100, 5) {
        model.updateSettings { copy(playbackDefaults = playbackDefaults.copy(subtitlePosition = it)) }
    }
    StepSetting("Auto-skip delay (s)", settings.autoSkipDelaySeconds?.toInt() ?: 0, 0..30, 1) {
        model.updateSettings { copy(autoSkipDelaySeconds = it.toUShort()) }
    }
    Caption("Changes apply to the next video.")
}

internal fun trackId(format: Format) = listOf(format.id, format.language, format.label,
    format.sampleMimeType, format.roleFlags).joinToString("|")

internal fun Player.restoreTracks(preference: ScopedTrackPref, tracks: Tracks) {
    val selection = trackSelectionParameters.buildUpon()
    for ((type, key) in listOf(C.TRACK_TYPE_AUDIO to preference.audioStreamId,
        C.TRACK_TYPE_TEXT to preference.subtitleStreamId)) {
        if (key == null) continue
        if (key == "off") {
            selection.setTrackTypeDisabled(type, true)
            continue
        }
        for (group in tracks.groups.filter { it.type == type }) {
            val index = (0 until group.length).firstOrNull {
                group.isTrackSupported(it) && trackId(group.getTrackFormat(it)) == key
            } ?: continue
            selection.setTrackTypeDisabled(type, false)
            selection.setOverrideForType(TrackSelectionOverride(group.mediaTrackGroup, index))
            break
        }
    }
    trackSelectionParameters = selection.build()
}
