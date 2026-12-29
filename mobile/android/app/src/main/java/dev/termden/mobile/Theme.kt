package dev.termden.mobile

import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/** termden's palette tokens (theme.rs), shared by every theme. */
data class Palette(
    val id: String,
    val name: String,
    val crust: Color,
    val mantle: Color,
    val base: Color,
    val surface0: Color,
    val surface1: Color,
    val overlay: Color,
    val subtext: Color,
    val text: Color,
    val red: Color,
    val green: Color,
    val yellow: Color,
    val blue: Color,
    val mauve: Color,
    val light: Boolean = false,
)

internal fun c(hex: Long) = Color(0xFF000000 or hex)

// PALETTES is generated: Themes.kt. Ids from before the PC's list map over.
private val RENAMED = mapOf("mocha" to "catppuccin-mocha", "latte" to "catppuccin-latte")

fun palette(id: String?) = PALETTES.firstOrNull { it.id == (RENAMED[id] ?: id) } ?: PALETTES[0]

val LocalPalette = staticCompositionLocalOf { PALETTES[0] }

/** Material components take their colours from the palette too. */
@Composable
fun TermdenTheme(p: Palette, content: @Composable () -> Unit) {
    val scheme = (if (p.light) lightColorScheme() else darkColorScheme()).copy(
        primary = p.blue,
        onPrimary = p.crust,
        secondary = p.mauve,
        background = p.crust,
        onBackground = p.text,
        surface = p.mantle,
        onSurface = p.text,
        surfaceVariant = p.base,
        onSurfaceVariant = p.subtext,
        surfaceContainer = p.mantle,
        surfaceContainerLow = p.mantle,
        surfaceContainerHigh = p.base,
        surfaceContainerHighest = p.surface0,
        outline = p.surface1,
        outlineVariant = p.surface0,
        error = p.red,
    )
    MaterialTheme(colorScheme = scheme) {
        CompositionLocalProvider(LocalPalette provides p, LocalContentColor provides p.text, content = content)
    }
}
