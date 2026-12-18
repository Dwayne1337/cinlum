package com.cinlum.android

import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.vector.ImageVector
import uniffi.cinlum_core.ThemeMode
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val inter = FontFamily(
    Font(R.font.inter_regular), Font(R.font.inter_medium, FontWeight.Medium),
    Font(R.font.inter_semibold, FontWeight.SemiBold), Font(R.font.inter_bold, FontWeight.Bold)
)

private fun role(size: Float, line: Int, weight: FontWeight = FontWeight.Normal) =
    TextStyle(fontFamily = inter, fontWeight = weight, fontSize = size.sp, lineHeight = line.sp)

private val type = Typography(
    headlineLarge = role(30f, 38, FontWeight.Bold),
    headlineMedium = role(24f, 32, FontWeight.Bold),
    headlineSmall = role(20f, 28, FontWeight.Bold),
    titleLarge = role(18f, 24, FontWeight.Bold),
    titleMedium = role(16f, 22, FontWeight.SemiBold),
    titleSmall = role(13f, 19, FontWeight.SemiBold),
    labelLarge = role(14f, 20, FontWeight.SemiBold),
    labelMedium = role(12f, 18, FontWeight.Medium),
    labelSmall = role(11.5f, 17, FontWeight.Medium),
    bodyLarge = role(16f, 24),
    bodyMedium = role(14f, 21),
    bodySmall = role(11.5f, 17)
)

val Gold = Color(0xFFE5A00D)
private val night = darkColorScheme(
    primary = Color(0xFFFFBF42), onPrimary = Color.Black,
    background = Color.Black, onBackground = Color(0xFFF5F5F5),
    surface = Color(0xFF141414), onSurface = Color(0xFFF5F5F5),
    surfaceContainer = Color(0xFF191919), surfaceContainerHigh = Color(0xFF222222),
    outline = Color(0xFF939393), outlineVariant = Color(0xFF303030),
    onSurfaceVariant = Color(0xFFB7B7BC), secondaryContainer = Color(0xFF3B2B0D),
    onSecondaryContainer = Color(0xFFFFC155)
)
private val oled = night.copy(surface = Color(0xFF0E1015), surfaceContainer = Color(0xFF07080B),
    surfaceContainerHigh = Color(0xFF141720))
private val day = lightColorScheme(
    primary = Color(0xFF875300), onPrimary = Color.White,
    background = Color(0xFFF5F6F9), onBackground = Color(0xFF111318),
    surface = Color.White, onSurface = Color(0xFF111318),
    surfaceContainer = Color(0xFFEBEEF4), surfaceContainerHigh = Color.White,
    outline = Color(0xFF737A87), outlineVariant = Color(0xFFDFE2E9),
    onSurfaceVariant = Color(0xFF525866), secondaryContainer = Color(0xFFFFEDC6),
    onSecondaryContainer = Color(0xFF754600)
)

fun palette(mode: ThemeMode, systemDark: Boolean): ColorScheme = when (mode) {
    ThemeMode.SYSTEM -> if (systemDark) night else day
    ThemeMode.LIGHT -> day
    ThemeMode.DARK -> night
    ThemeMode.OLED -> oled
}

val cardShape = RoundedCornerShape(8.dp)

@Composable
fun CinlumTheme(colors: ColorScheme, content: @Composable () -> Unit) =
    MaterialTheme(colorScheme = colors, typography = type,
        shapes = Shapes(small = cardShape, medium = cardShape, large = cardShape, extraLarge = RoundedCornerShape(14.dp)),
        content = content)

@Composable
fun PrimaryAction(title: String, modifier: Modifier = Modifier, enabled: Boolean = true, icon: ImageVector? = null, action: () -> Unit) {
    Button(onClick = action, enabled = enabled, shape = cardShape, modifier = modifier,
        colors = ButtonDefaults.buttonColors(containerColor = Gold, contentColor = Color(0xFF111318)),
        contentPadding = PaddingValues(horizontal = 18.dp, vertical = 12.dp)) {
        if (icon != null) {
            Icon(icon, null, Modifier.size(20.dp))
            Spacer(Modifier.width(6.dp))
        }
        Text(title)
    }
}

@Composable
fun Section(title: String) {
    Text(title, style = type.titleLarge)
}

@Composable
fun Caption(text: String) {
    Text(text, style = type.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
fun Entry(title: String, subtitle: String, icon: ImageVector? = null, onClick: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Surface(onClick = onClick, shape = cardShape, modifier = Modifier.fillMaxWidth()) {
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            if (icon != null) Icon(icon, null, Modifier.size(24.dp), tint = colors.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(title, style = type.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (subtitle.isNotBlank()) Caption(subtitle)
            }
            Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, null, tint = colors.onSurfaceVariant)
        }
    }
}

@Composable
fun Failure(message: String, retry: () -> Unit) {
    Column {
        Text(message, color = MaterialTheme.colorScheme.error)
        TextButton(onClick = retry) { Text("Try again") }
    }
}
