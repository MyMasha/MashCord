package com.mymasha.mashcord.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

object MashColors {
    val BgDeep = Color(0xFF111214)
    val BgRail = Color(0xFF1E1F22)
    val BgSurface = Color(0xFF2B2D31)
    val BgChat = Color(0xFF313338)
    val BgInput = Color(0xFF383A40)
    val AccentBlurple = Color(0xFF5865F2)
    val AccentGreen = Color(0xFF3FB950)
    val AccentAmber = Color(0xFFF0B232)
    val AccentRed = Color(0xFFDA373C)
    val TextPrimary = Color(0xFFF2F3F5)
    val TextSecondary = Color(0xFFB5BAC1)
    val TextMuted = Color(0xFF80848E)
    val Divider = Color(0xFF3F4147)
}

private val MashCordDarkScheme = darkColorScheme(
    primary = MashColors.AccentBlurple,
    onPrimary = Color.White,
    secondary = MashColors.AccentGreen,
    onSecondary = Color.Black,
    background = MashColors.BgChat,
    onBackground = MashColors.TextPrimary,
    surface = MashColors.BgSurface,
    onSurface = MashColors.TextPrimary,
    surfaceVariant = MashColors.BgInput,
    onSurfaceVariant = MashColors.TextSecondary,
    error = MashColors.AccentRed,
    onError = Color.White,
)

@Composable
fun MashCordTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = MashCordDarkScheme,
        content = content,
    )
}
