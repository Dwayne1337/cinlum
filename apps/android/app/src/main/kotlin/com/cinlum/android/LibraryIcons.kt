package com.cinlum.android

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.List
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.dp
import uniffi.cinlum_core.LibraryKind

private fun outline(name: String, data: String) =
    ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        .addPath(PathParser().parsePathString(data).toNodes(), stroke = SolidColor(Color.Black),
            strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round)
        .build()

val CopyIcon = outline("Copy", "M9 9H21V21H9Z M15 6V3H3V15H6")
val LibrariesIcon = outline("Libraries", "M4 4V20 M8 4V20 M12 4V20 M16 5L21 19")
val WatchlistIcon = outline("Watchlist", "M5 21V5Q5 3 7 3H17Q19 3 19 5V21L12 16Z")
val ServersIcon = outline("Servers", "M3 4H21V10H3Z M3 14H21V20H3Z M6 7H7 M6 17H7")
private val film = outline("Film", "M3 4H21V20H3Z M7 4V20 M17 4V20 M3 9H7 M3 15H7 M17 9H21 M17 15H21 M7 12H17")
private val television = outline("TV", "M2 5H22V18H2Z M8 21H16")
private val music = outline("Music", "M9 17V6L20 3V15 M9 17A3 3 0 1 1 3 17A3 3 0 1 1 9 17 M20 15A3 3 0 1 1 14 15A3 3 0 1 1 20 15")

fun libraryIcon(kind: LibraryKind) = when (kind) {
    LibraryKind.MOVIES, LibraryKind.HOME_VIDEOS -> film
    LibraryKind.SHOWS -> television
    LibraryKind.MUSIC -> music
    LibraryKind.PLAYLISTS -> Icons.AutoMirrored.Outlined.List
    else -> LibrariesIcon
}
