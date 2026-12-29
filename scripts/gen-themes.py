#!/usr/bin/env python3
"""Generate crates/app/src/themes.rs, and the phone's Themes.kt, from
Ghostty's bundled theme files.

Ghostty ships the iTerm2-Color-Schemes collection (MIT; colors from each
theme's authors) in /usr/share/ghostty/themes. To add a theme, add its file
name to THEMES and rerun:  python3 scripts/gen-themes.py
"""
import colorsys
import pathlib
import sys

SRC = pathlib.Path("/usr/share/ghostty/themes")
ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "crates/app/src/themes.rs"
PHONE = ROOT / "mobile/android/app/src/main/java/dev/termden/mobile/Themes.kt"
# The phone keeps its hand-tuned Mocha and Everforest, like the PC (theme.rs):
# crust, mantle, base, surface0, surface1, overlay, subtext, text, red, green,
# yellow, blue, mauve.
PHONE_KEEP = {
    "catppuccin-mocha": "11111b 181825 1e1e2e 313244 45475a 6c7086 a6adc8 cdd6f4 f38ba8 a6e3a1 f9e2af 89b4fa cba6f7",
    "everforest": "232a2e 2d353b 343f44 3d484d 475258 7a8478 9da9a0 d3c6aa e67e80 a7c080 dbbc7f 7fbbb3 d699b6",
}

# (Ghostty file name, termden id, display name). Order is the settings order.
THEMES = [
    ("Catppuccin Mocha", "catppuccin-mocha", "Catppuccin Mocha"),
    ("Catppuccin Macchiato", "catppuccin-macchiato", "Catppuccin Macchiato"),
    ("Catppuccin Frappe", "catppuccin-frappe", "Catppuccin Frappé"),
    ("Everforest Dark Med", "everforest", "Everforest"),
    ("Everforest Dark Hard", "everforest-hard", "Everforest Hard"),
    ("TokyoNight Night", "tokyo-night", "Tokyo Night"),
    ("TokyoNight Storm", "tokyo-night-storm", "Tokyo Night Storm"),
    ("TokyoNight Moon", "tokyo-night-moon", "Tokyo Night Moon"),
    ("Gruvbox Dark", "gruvbox-dark", "Gruvbox Dark"),
    ("Gruvbox Material Dark", "gruvbox-material-dark", "Gruvbox Material"),
    ("Nord", "nord", "Nord"),
    ("Dracula", "dracula", "Dracula"),
    ("Rose Pine", "rose-pine", "Rosé Pine"),
    ("Rose Pine Moon", "rose-pine-moon", "Rosé Pine Moon"),
    ("Kanagawa Wave", "kanagawa-wave", "Kanagawa Wave"),
    ("Kanagawa Dragon", "kanagawa-dragon", "Kanagawa Dragon"),
    ("Atom One Dark", "one-dark", "One Dark"),
    ("GitHub Dark Default", "github-dark", "GitHub Dark"),
    ("GitHub Dark Dimmed", "github-dark-dimmed", "GitHub Dark Dimmed"),
    ("iTerm2 Solarized Dark", "solarized-dark", "Solarized Dark"),
    ("Ayu", "ayu-dark", "Ayu Dark"),
    ("Ayu Mirage", "ayu-mirage", "Ayu Mirage"),
    ("Nightfox", "nightfox", "Nightfox"),
    ("Carbonfox", "carbonfox", "Carbonfox"),
    ("Monokai Pro", "monokai-pro", "Monokai Pro"),
    ("Night Owl", "night-owl", "Night Owl"),
    ("Oxocarbon", "oxocarbon", "Oxocarbon"),
    ("Poimandres", "poimandres", "Poimandres"),
    ("Vesper", "vesper", "Vesper"),
    ("Sonokai", "sonokai", "Sonokai"),
    ("Flexoki Dark", "flexoki-dark", "Flexoki Dark"),
    ("Modus Vivendi", "modus-vivendi", "Modus Vivendi"),
    ("Melange Dark", "melange-dark", "Melange Dark"),
    ("Iceberg Dark", "iceberg-dark", "Iceberg Dark"),
    ("Material Ocean", "material-ocean", "Material Ocean"),
    ("Tomorrow Night", "tomorrow-night", "Tomorrow Night"),
    ("Catppuccin Latte", "catppuccin-latte", "Catppuccin Latte"),
    ("TokyoNight Day", "tokyo-night-day", "Tokyo Night Day"),
    ("Gruvbox Light", "gruvbox-light", "Gruvbox Light"),
    ("Everforest Light Med", "everforest-light", "Everforest Light"),
    ("Rose Pine Dawn", "rose-pine-dawn", "Rosé Pine Dawn"),
    ("Kanagawa Lotus", "kanagawa-lotus", "Kanagawa Lotus"),
    ("One Half Light", "one-light", "One Light"),
    ("GitHub Light Default", "github-light", "GitHub Light"),
    ("iTerm2 Solarized Light", "solarized-light", "Solarized Light"),
    ("Ayu Light", "ayu-light", "Ayu Light"),
    ("Dayfox", "dayfox", "Dayfox"),
    ("Flexoki Light", "flexoki-light", "Flexoki Light"),
    ("Modus Operandi", "modus-operandi", "Modus Operandi"),
    ("Melange Light", "melange-light", "Melange Light"),
    ("Monokai Pro Light", "monokai-pro-light", "Monokai Pro Light"),
]


def hex6(value: str) -> str:
    value = value.strip().lstrip("#")
    if len(value) != 6:
        raise ValueError(f"not a #rrggbb color: {value}")
    return "0x" + value.lower()


def parse(path: pathlib.Path) -> dict:
    ansi, keys = [None] * 16, {}
    for line in path.read_text().splitlines():
        if "=" not in line or line.lstrip().startswith("#"):
            continue
        key, value = (part.strip() for part in line.split("=", 1))
        if key == "palette":
            index, color = value.split("=", 1)
            ansi[int(index)] = hex6(color)
        else:
            keys[key] = value
    if None in ansi:
        raise ValueError(f"{path.name}: incomplete palette")
    return {
        "ansi": ansi,
        "bg": hex6(keys["background"]),
        "fg": hex6(keys["foreground"]),
        "cursor": hex6(keys.get("cursor-color", keys["foreground"])),
    }


def luminance(hex_value: str) -> float:
    v = int(hex_value, 16)
    r, g, b = (v >> 16) & 255, (v >> 8) & 255, v & 255
    return (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255


def rgb(h: str) -> tuple:
    v = int(h, 16)
    return ((v >> 16) & 255) / 255, ((v >> 8) & 255) / 255, (v & 255) / 255


def hexs(c: tuple) -> str:
    return "".join(f"{round(max(0, min(1, x)) * 255):02x}" for x in c)


def mix(a: str, b: str, t: float) -> str:
    return hexs(tuple(x + (y - x) * t for x, y in zip(rgb(a), rgb(b))))


def wcag(h: str) -> float:
    lin = lambda v: v / 12.92 if v <= 0.03928 else ((v + 0.055) / 1.055) ** 2.4
    r, g, b = map(lin, rgb(h))
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def readable(h: str, bg: str, dark: bool, low: float) -> str:
    """theme.rs's readable(): step the lightness until the contrast on bg
    reaches low, so a pale yellow on a white page still reads."""
    for _ in range(40):
        x, y = wcag(h), wcag(bg)
        if (max(x, y) + 0.05) / (min(x, y) + 0.05) >= low:
            break
        hh, l, ss = colorsys.rgb_to_hls(*rgb(h))
        h = hexs(colorsys.hls_to_rgb(hh, min(1, max(0, l + (0.02 if dark else -0.02))), ss))
    return h


def phone_palette(theme_id: str, t: dict, dark: bool) -> list:
    """The phone's tokens: its screens sit on crust with cards on base, so a
    dark theme's own background is the page and cards are a shade lighter;
    a light theme's background is the cards on a slightly darker page."""
    if theme_id in PHONE_KEEP:
        return PHONE_KEEP[theme_id].split()
    bg, a = t["bg"][2:], [x[2:] for x in t["ansi"]]
    fg = readable(t["fg"][2:], bg, dark, 4.5)
    if dark:
        crust, mantle, base = bg, mix(bg, fg, 0.035), mix(bg, fg, 0.07)
    else:
        crust, mantle, base = mix(bg, fg, 0.07), mix(bg, fg, 0.035), bg
    accent = lambda c: readable(c, base, dark, 3.0)
    return [crust, mantle, base, mix(bg, fg, 0.15), mix(bg, fg, 0.26), mix(bg, fg, 0.45), mix(bg, fg, 0.72), fg] + [
        accent(a[i]) for i in (1, 2, 3, 4, 5)
    ]


def main() -> int:
    rows, ids, phone = [], set(), []
    for file, theme_id, name in THEMES:
        assert theme_id not in ids, theme_id
        ids.add(theme_id)
        t = parse(SRC / file)
        dark = "true" if luminance(t["bg"]) < 0.5 else "false"
        ansi = ", ".join(t["ansi"])
        colors = ", ".join(f"c(0x{x})" for x in phone_palette(theme_id, t, dark == "true"))
        light = "" if dark == "true" else ", light = true"
        phone.append(f'    Palette("{theme_id}", "{name}", {colors}{light}),')
        rows.append(
            f'    ThemeDef {{\n        id: "{theme_id}",\n        name: "{name}",\n'
            f"        dark: {dark},\n        bg: {t['bg']},\n        fg: {t['fg']},\n"
            f"        cursor: {t['cursor']},\n"
            f"        ansi: [{ansi}],\n    }},"
        )
    OUT.write_text(
        "//! Generated by scripts/gen-themes.py from Ghostty's theme files\n"
        "//! (iTerm2-Color-Schemes, MIT). Do not edit by hand; rerun the script.\n\n"
        "/// A theme as published: terminal palette plus background/foreground.\n"
        "pub struct ThemeDef {\n"
        "    pub id: &'static str,\n    pub name: &'static str,\n    pub dark: bool,\n"
        "    pub bg: u32,\n    pub fg: u32,\n    pub cursor: u32,\n"
        "    pub ansi: [u32; 16],\n}\n\n"
        f"pub const THEMES: [ThemeDef; {len(rows)}] = [\n" + "\n".join(rows) + "\n];\n"
    )
    PHONE.write_text(
        "// Generated by scripts/gen-themes.py from Ghostty's theme files\n"
        "// (iTerm2-Color-Schemes, MIT), the same list as the PC. Do not edit by hand.\n\n"
        "package dev.termden.mobile\n\n"
        "val PALETTES = listOf(\n" + "\n".join(phone) + "\n)\n"
    )
    print(f"wrote {len(rows)} themes to {OUT} and {PHONE}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
