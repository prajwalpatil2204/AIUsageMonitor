//! Colors, fonts and sizes of the dashboard.

use super::types::{Hue, Tone};
use crate::native;
use aim_core::settings::Material;
use gpui::{rems, rgb, App, Global, Hsla, Rems};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub material: Material,
    /// Behind the menu and the title bar. The material shows through it.
    pub window: Hsla,
    /// Behind the cards.
    pub page: Hsla,
    pub base: Hsla,
    pub content: Hsla,
    pub raised: Hsla,
    pub line: Hsla,
    pub ink: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    /// Background of the selected row.
    pub soft: Hsla,
    pub track: Hsla,
}

impl Global for Theme {}

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Theme {
    pub fn new(dark: bool) -> Theme {
        if dark {
            Theme {
                dark,
                material: Material::Opaque,
                window: color(0x101012),
                page: color(0x18191b),
                base: color(0x101012),
                content: color(0x18191b),
                raised: color(0x1f2022),
                line: color(0x2a2b2e),
                ink: color(0xf2f2f5),
                muted: color(0xb8b8c2),
                subtle: color(0x9a9aa5),
                accent: color(0x7cb4ff),
                on_accent: color(0x10203a),
                soft: color(0x223247),
                track: color(0x3a3a42),
            }
        } else {
            Theme {
                dark,
                material: Material::Opaque,
                window: color(0xf3f3f6),
                page: color(0xffffff),
                base: color(0xf3f3f6),
                content: color(0xffffff),
                raised: color(0xf7f7fa),
                line: color(0xe4e4ea),
                ink: color(0x1b1b20),
                muted: color(0x55555f),
                subtle: color(0x6b6b76),
                accent: color(0x2b6cb0),
                on_accent: color(0xffffff),
                soft: color(0xe8f0fa),
                track: color(0xe6e6ec),
            }
        }
    }

    /// The same colors on a material of Windows. `tint` is the share of the own color over it.
    pub fn on(self, material: Material, tint: f32) -> Theme {
        if material == Material::Opaque {
            return self;
        }
        // Acrylic is lighter than the page. More of it would hide the edges of the cards.
        let page = if material == Material::Acrylic { 0.94 } else { 0.7 };
        Theme { material, window: self.base.opacity(tint), page: self.content.opacity(page), ..self }
    }

    pub fn of(cx: &App) -> Theme {
        cx.try_global::<Theme>().copied().unwrap_or_else(|| Theme::new(false))
    }

    pub fn tone(&self, tone: Tone) -> Hsla {
        match (tone, self.dark) {
            (Tone::Ok, false) => color(0x15803d),
            (Tone::Ok, true) => color(0x4ade80),
            (Tone::Warn, false) => color(0xb45309),
            (Tone::Warn, true) => color(0xfbbf24),
            (Tone::Danger, false) => color(0xb42318),
            (Tone::Danger, true) => color(0xf87171),
            (Tone::Info, _) => self.accent,
            (Tone::Neutral, _) => self.muted,
        }
    }

    /// The same for a value, which is not pale when there is nothing to say.
    pub fn ink_of(&self, tone: Tone) -> Hsla {
        if tone == Tone::Neutral {
            self.ink
        } else {
            self.tone(tone)
        }
    }

    pub fn hue(&self, hue: Hue) -> Hsla {
        color(match (hue, self.dark) {
            (Hue::Blue, false) => 0x2b6cb0,
            (Hue::Blue, true) => 0x7cb4ff,
            (Hue::Green, false) => 0x15803d,
            (Hue::Green, true) => 0x4ade80,
            (Hue::Amber, false) => 0xd98a1c,
            (Hue::Amber, true) => 0xfbbf24,
            (Hue::Violet, false) => 0x7c4fd0,
            (Hue::Violet, true) => 0xb79bff,
            (Hue::Sky, false) => 0x0e93b8,
            (Hue::Sky, true) => 0x5fd3ee,
            (Hue::Pink, false) => 0xc93d74,
            (Hue::Pink, true) => 0xf58ab2,
        })
    }

    /// Background of something under the pointer.
    pub fn hover(&self) -> Hsla {
        self.ink.opacity(0.06)
    }
}

/// A length in pixels that follows the text size of the window.
pub fn u(length: f32) -> Rems {
    rems(length / 16.0)
}

/// "Segoe UI Variable Text" is a part of Windows 11 only.
pub fn text_font() -> &'static str {
    static FONT: OnceLock<&str> = OnceLock::new();
    FONT.get_or_init(|| native::first_font(&["Segoe UI Variable Text", "Segoe UI"]))
}

/// Windows 10 has the same symbols in a font with another name.
pub fn icon_font() -> &'static str {
    static FONT: OnceLock<&str> = OnceLock::new();
    FONT.get_or_init(|| native::first_font(&["Segoe Fluent Icons", "Segoe MDL2 Assets"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contrast as defined by WCAG: 4.5 is needed for small text.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let light = |c: Hsla| {
            let c = c.to_rgb();
            let part = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b)
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        a.max(b) / a.min(b)
    }

    /// Windows 10 only blurs, so in the worst case there is plain black or white behind.
    #[test]
    fn text_can_be_read_on_a_blurred_window() {
        for dark in [false, true] {
            let t = Theme::new(dark).on(Material::Acrylic, 0.9);
            let behind: Hsla = if dark { color(0xffffff) } else { color(0x000000) };
            let back: Hsla = behind.blend(t.window);
            for text in [t.ink, t.muted] {
                assert!(contrast(text, back) >= 4.5, "dark {dark}: {text:?}: {}", contrast(text, back));
            }
        }
    }

    #[test]
    fn text_can_be_read_in_both_themes() {
        for dark in [false, true] {
            let t = Theme::new(dark);
            for back in [t.base, t.content] {
                for text in [t.ink, t.muted, t.subtle, t.accent, t.tone(Tone::Ok), t.tone(Tone::Warn), t.tone(Tone::Danger)] {
                    assert!(contrast(text, back) >= 4.5, "dark {dark}: {text:?} on {back:?}: {}", contrast(text, back));
                }
            }
            assert!(contrast(t.on_accent, t.accent) >= 4.5);
        }
    }
}
