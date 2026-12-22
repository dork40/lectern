"""Colour themes: Lamplight (Lectern's own, light and dark), "System" (follow the desktop) and the
same ten as Lectern for Android.

A theme overrides libadwaita's named colours with a CSS provider and forces dark or light,
so every widget repaints without any other code knowing themes exist.
"""
from dataclasses import dataclass


@dataclass(frozen=True)
class Palette:
    id: str
    name: str
    blurb: str
    black: str
    bg: str
    surface: str
    surface2: str
    stroke: str
    text: str
    muted: str
    accent: str
    on_accent: str
    good: str
    light: bool = False
    shade: str = ""        # the reading light's shade; the accent when empty
    glow: str = "#F7C85A"  # the colour of its light


SYSTEM = "system"
DEFAULT = "lamplight"

# Lectern's own look. Follows the desktop's light/dark preference.
EVENING = Palette("lamplight", "Lamplight", "Plum evening, warm lamp. Turns to paper in light mode", "#1C1220",
                  "#231827", "#2F2235", "#3B2C42", "#4C3A54", "#F9F0E4", "#C3B2C4", "#F7C85A", "#2B1808",
                  "#9BD0AC", shade="#F08A6C")
MORNING = Palette("lamplight", "Lamplight", EVENING.blurb, "#FFFCF6", "#FAF1E4", "#FFFCF6", "#F1E4D2",
                  "#DDCBB4", "#2C1D30", "#6B5868", "#A23E27", "#FFFFFF", "#2E6B4A", light=True,
                  shade="#C9573A", glow="#FFD36B")

PALETTES = (
    Palette("lectern", "Lectern", "The original soft violet", "#000000", "#0B0A0E", "#15131A", "#1E1B25",
            "#2A2633", "#F1ECF7", "#9C95A8", "#D3B2FF", "#1D1028", "#7FDDB0"),
    Palette("mono", "Monochrome", "Black and white, nothing else", "#000000", "#070707", "#101010", "#1A1A1A",
            "#2B2B2B", "#FFFFFF", "#9A9A9A", "#FFFFFF", "#000000", "#DADADA", glow="#FFFFFF"),
    Palette("paper", "Paper", "Light, for reading in daylight", "#FBFAF7", "#F4F2ED", "#FFFFFF", "#EDEAE3",
            "#D9D4CA", "#1A1917", "#5F5B54", "#2F6F4F", "#FFFFFF", "#2F6F4F", light=True),
    Palette("arch", "Arch", "Arch blue on true black", "#000000", "#07090B", "#0E1317", "#151C22",
            "#1F2A33", "#E8F2F8", "#8CA3B0", "#1793D1", "#00151F", "#4FD6BE"),
    Palette("terminal", "Terminal", "Phosphor green on black", "#000000", "#050705", "#0B100B", "#121A12",
            "#1E2A1E", "#D6F5D6", "#7FA87F", "#4AF626", "#041004", "#4AF626"),
    Palette("forest", "Forest", "Soft green, easy at night", "#000000", "#0A0F0C", "#111A14", "#18231C",
            "#24332A", "#E6F0E8", "#93A89A", "#8FD6A0", "#07160C", "#8FD6A0"),
    Palette("nord", "Nord", "Cold northern blue", "#000000", "#0C1016", "#141A22", "#1D242E",
            "#2B3440", "#E5ECF4", "#93A1B3", "#88C0D0", "#07131A", "#A3BE8C"),
    Palette("ember", "Ember", "Warm amber, like a lamp", "#000000", "#100C08", "#1A140E", "#241C14",
            "#33281D", "#F5EDE2", "#B09C85", "#E8A33D", "#1C1005", "#D9C27A"),
    Palette("rose", "Rosé", "Dusty pink and plum", "#000000", "#110A0E", "#1B1016", "#26171F",
            "#35222C", "#F6E9EF", "#B596A4", "#EBA0B8", "#1E0A12", "#D6A7C6"),
    Palette("ink", "Ink", "Deep indigo, almost navy", "#000000", "#080A12", "#10131F", "#171B2B",
            "#232A3F", "#E7EAF6", "#959BB8", "#8E9BFF", "#080A1A", "#7FDDB0"),
)


def by_id(theme_id, dark=True):
    """The palette for a theme, or None for "system"."""
    if theme_id == DEFAULT:
        return EVENING if dark else MORNING
    return next((p for p in PALETTES if p.id == theme_id), None)


def css_for(p: Palette):
    """libadwaita 1.6+ colour variables for one palette."""
    pairs = {
        "window-bg-color": p.bg, "window-fg-color": p.text,
        "view-bg-color": p.black, "view-fg-color": p.text,
        "headerbar-bg-color": p.bg, "headerbar-fg-color": p.text, "headerbar-backdrop-color": p.bg,
        "headerbar-border-color": p.stroke,
        "sidebar-bg-color": p.surface, "sidebar-fg-color": p.text, "sidebar-backdrop-color": p.surface,
        "card-bg-color": p.surface, "card-fg-color": p.text,
        "dialog-bg-color": p.surface, "dialog-fg-color": p.text,
        "popover-bg-color": p.surface2, "popover-fg-color": p.text,
        "thumbnail-bg-color": p.surface2, "thumbnail-fg-color": p.text,
        "accent-bg-color": p.accent, "accent-fg-color": p.on_accent, "accent-color": p.accent,
        "success-color": p.good, "lamp-glow": p.glow, "lamp-shade": p.shade or p.accent,
    }
    lines = [f"  --{k}: {v};" for k, v in pairs.items()]
    # pre-1.6 named colours too, for older libadwaita
    named = "\n".join(f"@define-color {k.replace('-', '_')} {v};" for k, v in pairs.items())
    return f"{named}\n:root {{\n" + "\n".join(lines) + "\n}\n"
