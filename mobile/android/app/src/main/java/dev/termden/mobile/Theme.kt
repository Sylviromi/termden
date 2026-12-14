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

private fun c(hex: Long) = Color(0xFF000000 or hex)

val PALETTES = listOf(
    Palette("mocha", "Mocha", c(0x11111b), c(0x181825), c(0x1e1e2e), c(0x313244), c(0x45475a), c(0x6c7086), c(0xa6adc8), c(0xcdd6f4), c(0xf38ba8), c(0xa6e3a1), c(0xf9e2af), c(0x89b4fa), c(0xcba6f7)),
    Palette("everforest", "Everforest", c(0x232a2e), c(0x2d353b), c(0x343f44), c(0x3d484d), c(0x475258), c(0x7a8478), c(0x9da9a0), c(0xd3c6aa), c(0xe67e80), c(0xa7c080), c(0xdbbc7f), c(0x7fbbb3), c(0xd699b6)),
    Palette("nord", "Nord", c(0x242933), c(0x2e3440), c(0x3b4252), c(0x434c5e), c(0x4c566a), c(0x616e88), c(0xd8dee9), c(0xeceff4), c(0xbf616a), c(0xa3be8c), c(0xebcb8b), c(0x81a1c1), c(0xb48ead)),
    Palette("latte", "Latte", c(0xdce0e8), c(0xe6e9ef), c(0xeff1f5), c(0xccd0da), c(0xbcc0cc), c(0x9ca0b0), c(0x6c6f85), c(0x4c4f69), c(0xd20f39), c(0x40a02b), c(0xdf8e1d), c(0x1e66f5), c(0x8839ef), light = true),
    Palette("graphite", "Graphite", c(0x18191d), c(0x1a1c1f), c(0x1c1e22), c(0x333438), c(0x45464a), c(0x777a7f), c(0xaaaeb3), c(0xd2d6dc), c(0xf19f9f), c(0xb9d5b1), c(0xcfba97), c(0xa5c6de), c(0xccbedd)),
    Palette("dracula", "Dracula", c(0x22232d), c(0x252732), c(0x282a36), c(0x3e3f4a), c(0x4f505a), c(0x909194), c(0xcacbc9), c(0xf8f8f2), c(0xff6e6e), c(0x69ff94), c(0xffffa5), c(0xd6acff), c(0xff92df)),
    Palette("gruvbox-dark", "Gruvbox Dark", c(0x222222), c(0x252525), c(0x282828), c(0x3e3e3e), c(0x4f4f4f), c(0x8a826d), c(0xc0b494), c(0xebdbb2), c(0xfb4934), c(0xb8bb26), c(0xfabd2f), c(0x83a598), c(0xd3869b)),
    Palette("tokyo-night-storm", "Tokyo Night Storm", c(0x1e2232), c(0x212536), c(0x24283b), c(0x3a3e4f), c(0x4b4f5e), c(0x727998), c(0x9ea6cc), c(0xc0caf5), c(0xf7768e), c(0x9ece6a), c(0xe0af68), c(0x7aa2f7), c(0xbb9af7)),
)

fun palette(id: String?) = PALETTES.firstOrNull { it.id == id } ?: PALETTES[0]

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
