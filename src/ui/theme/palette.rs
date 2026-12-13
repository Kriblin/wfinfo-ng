//! Color tokens of the "Relay Instrument" theme.
//!
//! Neutral ink carries the layout. Accent colors are semantic and appear only when they mean
//! something: gold is value and the best pick, cyan is a part the inventory still needs, green is
//! ready or done, amber is work in progress and red is an error.

use eframe::egui::Color32;

/// Window background.
pub const BG: Color32 = Color32::from_rgb(0x0D, 0x10, 0x15);
/// Panels and cards.
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x1A, 0x21);
/// Raised surfaces: buttons, fields, hovered rows.
pub const RAISED: Color32 = Color32::from_rgb(0x1C, 0x23, 0x2C);
/// Hovered raised surfaces.
pub const RAISED_HOVER: Color32 = Color32::from_rgb(0x25, 0x2E, 0x39);
/// Hairline borders and separators.
pub const HAIRLINE: Color32 = Color32::from_rgb(0x2A, 0x32, 0x3D);
/// Stronger borders, such as a focused field.
pub const HAIRLINE_STRONG: Color32 = Color32::from_rgb(0x3D, 0x47, 0x55);

/// Primary text.
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE1, 0xD6);
/// Secondary text: labels, units, hints.
pub const MUTED: Color32 = Color32::from_rgb(0x8C, 0x93, 0xA0);

/// Value and the best pick.
pub const GOLD: Color32 = Color32::from_rgb(0xD9, 0xB4, 0x5A);
/// A part the inventory still needs.
pub const CYAN: Color32 = Color32::from_rgb(0x38, 0xC8, 0xF0);
/// Ready to build, saved, found.
pub const GREEN: Color32 = Color32::from_rgb(0x6F, 0xCF, 0x8E);
/// Work in progress, unsaved, differs.
pub const AMBER: Color32 = Color32::from_rgb(0xF0, 0xA0, 0x40);
/// Errors.
pub const RED: Color32 = Color32::from_rgb(0xE5, 0x60, 0x4F);

/// Text drawn on a gold fill.
pub const ON_GOLD: Color32 = BG;

/// Overlay card fill: [`BG`] at 90 % opacity (premultiplied), so cards stay readable over any
/// game scene.
pub const OVERLAY_FILL: Color32 = Color32::from_rgba_premultiplied(11, 14, 18, 230);

/// What a colored element means. Each tone has one color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Value,
    Needed,
    Success,
    Working,
    Error,
}

impl Tone {
    pub const fn color(self) -> Color32 {
        match self {
            Tone::Neutral => MUTED,
            Tone::Value => GOLD,
            Tone::Needed => CYAN,
            Tone::Success => GREEN,
            Tone::Working => AMBER,
            Tone::Error => RED,
        }
    }
}

/// WCAG 2 contrast ratio between two opaque colors, from 1 to 21.
#[cfg(test)]
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    fn channel(value: u8) -> f32 {
        let c = value as f32 / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn luminance(color: Color32) -> f32 {
        0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
    }
    let (la, lb) = (luminance(a), luminance(b));
    let (light, dark) = if la > lb { (la, lb) } else { (lb, la) };
    (light + 0.05) / (dark + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TONES: [Tone; 6] = [
        Tone::Neutral,
        Tone::Value,
        Tone::Needed,
        Tone::Success,
        Tone::Working,
        Tone::Error,
    ];

    #[test]
    fn contrast_ratio_matches_known_values() {
        let ratio = contrast_ratio(Color32::WHITE, Color32::BLACK);
        assert!((ratio - 21.0).abs() < 0.01, "{ratio}");
        assert!((contrast_ratio(GOLD, GOLD) - 1.0).abs() < 0.001);
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        for surface in [BG, PANEL, RAISED] {
            for text in [TEXT, MUTED] {
                let ratio = contrast_ratio(text, surface);
                assert!(ratio >= 4.5, "{text:?} on {surface:?}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn tones_are_readable_as_text_on_panels() {
        for surface in [BG, PANEL] {
            for tone in TONES {
                let ratio = contrast_ratio(tone.color(), surface);
                assert!(ratio >= 4.5, "{tone:?} on {surface:?}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn text_on_gold_is_readable() {
        assert!(contrast_ratio(ON_GOLD, GOLD) >= 4.5);
    }
}
