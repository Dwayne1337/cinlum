package com.cinlum.android

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountCircle
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.*
import androidx.compose.runtime.*
import uniffi.cinlum_core.CacheAhead
import uniffi.cinlum_core.TranscodeQuality
import uniffi.cinlum_core.VideoFit
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import uniffi.cinlum_core.ThemeMode

@Composable
fun Settings(model: LibraryModel, state: LibraryState, open: (Page) -> Unit) {
    LazyColumn(verticalArrangement = Arrangement.spacedBy(12.dp),
        contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp + LocalVideoInset.current)) {
        item { Section("Account") }
        item { Entry("Profiles", state.profile.name, Icons.Outlined.AccountCircle) { open(Page.Profiles) } }
        item {
            val count = state.servers.size
            val summary = when (count) {
                0 -> "Connect Plex, Jellyfin or Emby"
                1 -> state.servers.single().name
                else -> "$count servers"
            }
            Entry("Servers", summary, ServersIcon) { open(Page.Servers) }
        }
        item {
            Spacer(Modifier.height(12.dp))
            Section("Appearance")
        }
        item {
            val minimum = (76 * LocalDensity.current.fontScale).dp
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val columns = when {
                    maxWidth >= minimum * 4 + 30.dp -> 4
                    maxWidth >= minimum * 2 + 10.dp -> 2
                    else -> 1
                }
                ThemeChoices(model, columns)
            }
        }
        item { Caption(if (model.theme == ThemeMode.SYSTEM) "Follows your device’s light or dark appearance."
            else "Select System to follow your device’s appearance.") }
        model.settings?.let { settings ->
            val defaults = settings.playbackDefaults
            item { Entry("Services", "Catalogs, Watch Together and Companion Remote") { open(Page.Services) } }
            item { Entry("Customize Home", "Choose and arrange your shelves") { open(Page.Customize) } }
            item { Section("Playback") }
            item {
                Choice("Music quality", settings.audioQuality,
                    uniffi.cinlum_core.AudioQualityPreset.entries.associateWith {
                        if (it.name == "ORIGINAL") "Original" else it.name.removePrefix("KBPS") + " kbps"
                    }) { quality -> model.updateSettings { copy(audioQuality = quality) } }
                Caption("Music quality applies to Jellyfin and Emby universal audio streams.")
            }
            item {
                Surface(shape = cardShape) {
                    Column {
                        Choice("When selecting a video", settings.playOnVideoSelect,
                            mapOf(false to "Show details", true to "Play or resume")) { play ->
                            model.updateSettings { copy(playOnVideoSelect = play) }
                        }
                        if (settings.playOnVideoSelect) Caption("Press and hold a poster for more options.")
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        Choice("Automatic Picture in Picture", model.automaticPiP,
                            mapOf(true to "On", false to "Off"), model::chooseAutomaticPiP)
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        Choice("Quality", settings.transcodeQuality, qualities) { quality ->
                            model.updateSettings { copy(transcodeQuality = quality) }
                        }
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        Choice("Video upscaling", settings.shaderPreset, videoPresets) { preset ->
                            model.updateSettings { copy(shaderPreset = preset) }
                        }
                        Caption("For SDR video up to 720p on compatible GPUs. High quality can increase battery use.")
                        BufferChoice(model)
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        Choice("Video fit", defaults.fit, VideoFit.entries.associateWith { it.label }) { mode ->
                            model.updateSettings { copy(playbackDefaults = playbackDefaults.copy(fit = mode)) }
                        }
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        Choice("Speed", defaults.speed, speeds.associateWith { speedLabel(it) }) { speed ->
                            model.updateSettings { copy(playbackDefaults = playbackDefaults.copy(speed = speed)) }
                        }
                        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                        ZoomSetting(defaults.zoom, model.saving) { selected ->
                            model.updateSettings { copy(playbackDefaults = playbackDefaults.copy(zoom = selected)) }
                        }
                    }
                }
            }
            item { TrackSettings(model, settings) }
            item { TransferSettings(model) }
            item { Caption("Buffer ahead updates during playback, within memory limits. Quality applies to the next stream. Pinch to zoom. Double-tap either side to skip 10 seconds.") }
        }
    }
}

@Composable
internal fun ZoomSlider(
    zoom: Float, onZoom: (Float) -> Unit, enabled: Boolean = true, onFinished: (() -> Unit)? = null
) {
    val state = remember { SliderState(zoom, steps = 49, trackRange = 0.5f..3f) }
    // Reset and failed saves can both change the value outside a drag.
    state.value = zoom
    Slider(state = state, onValueChange = onZoom, enabled = enabled, onValueChangeFinished = onFinished)
}

@Composable
internal fun ZoomSetting(saved: Double, saving: Boolean, save: (Double) -> Unit) {
    var preview by remember(saved, saving) { mutableStateOf<Float?>(null) }
    val zoom = preview ?: saved.toFloat()
    Column(Modifier.padding(horizontal = 16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("Zoom", Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            Text(zoomLabel(zoom))
            TextButton(enabled = !saving, onClick = { save(1.0) }) { Text("Reset") }
        }
        ZoomSlider(zoom, { preview = it }, enabled = !saving, onFinished = {
            preview?.let { save(it.toDouble()) }
            preview = null
        })
    }
}

@Composable
internal fun BufferChoice(model: LibraryModel) {
    val settings = model.settings ?: return
    Choice("Buffer ahead", settings.cacheAhead, mapOf(
        CacheAhead.AUTOMATIC to "Automatic",
        CacheAhead.THIRTY_SECONDS to "30 seconds",
        CacheAhead.ONE_MINUTE to "1 minute",
        CacheAhead.TWO_MINUTES to "2 minutes",
        CacheAhead.FIVE_MINUTES to "5 minutes",
    )) { target ->
        model.updateSettings { copy(cacheAhead = target) }
    }
}

private val qualities = mapOf(
    TranscodeQuality.ORIGINAL to "Original",
    TranscodeQuality.P1080_MBPS20 to "1080p · 20 Mbps",
    TranscodeQuality.P1080_MBPS12 to "1080p · 12 Mbps",
    TranscodeQuality.P1080_MBPS8 to "1080p · 8 Mbps",
    TranscodeQuality.P720_MBPS4 to "720p · 4 Mbps",
    TranscodeQuality.P720_MBPS2 to "720p · 2 Mbps",
    TranscodeQuality.P480_MBPS1_5 to "480p · 1.5 Mbps",
    TranscodeQuality.P360_KBPS720 to "360p · 720 kbps",
    TranscodeQuality.P240_KBPS320 to "240p · 320 kbps"
)

@Composable
private fun <T> Choice(title: String, current: T, choices: Map<T, String>, select: (T) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        Surface(onClick = { expanded = true }) {
            Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                Text(choices[current] ?: current.toString(), color = MaterialTheme.colorScheme.primary)
            }
        }
        DropdownMenu(expanded, { expanded = false }) {
            choices.forEach { (value, label) ->
                DropdownMenuItem(text = { Text(label) }, onClick = { expanded = false; select(value) })
            }
        }
    }
}

@Composable
private fun ThemeChoices(model: LibraryModel, columns: Int) {
    FlowRow(Modifier.fillMaxWidth().selectableGroup(), maxItemsInEachRow = columns,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        for (mode in ThemeMode.entries) {
            val selected = model.theme == mode
            val colors = MaterialTheme.colorScheme
            val preview = palette(mode, isSystemInDarkTheme())
            Column(Modifier.weight(1f).clip(cardShape)
                .selectable(selected, role = Role.RadioButton) { model.chooseTheme(mode) },
                horizontalAlignment = Alignment.CenterHorizontally) {
                Row(Modifier.fillMaxWidth().height(64.dp).background(preview.background, cardShape)
                    .border(if (selected) 2.dp else 1.dp, if (selected) Gold else colors.outlineVariant, cardShape)
                    .padding(8.dp), horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Box(Modifier.width(12.dp).fillMaxHeight().background(preview.surfaceContainer))
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                        Box(Modifier.fillMaxWidth().height(22.dp).background(preview.surfaceContainerHigh))
                        Box(Modifier.fillMaxWidth(0.7f).height(4.dp).background(Gold))
                        Box(Modifier.fillMaxWidth().height(4.dp).background(preview.onSurfaceVariant))
                    }
                }
                Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                    if (selected) Icon(Icons.Outlined.Check, null, Modifier.size(15.dp), tint = colors.primary)
                    val label = if (mode == ThemeMode.OLED) "OLED" else mode.name.lowercase().replaceFirstChar { it.uppercase() }
                    Text(label, style = MaterialTheme.typography.titleSmall)
                }
            }
        }
    }
}
