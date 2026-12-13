//! The "Relay Instrument" look: dark ink panels, hairline borders, chamfered cards, an angular
//! display face for labels and monospaced numbers.
//!
//! [`install`] is called once on the shared context, so every window and overlay uses it.

pub mod palette;
pub mod widgets;

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Vec2,
};

pub use palette::Tone;
use palette::*;

const DISPLAY_FONT: &str = "ChakraPetch-SemiBold";
const BODY_FONT: &str = "IBMPlexSans-Regular";
const MONO_FONT: &str = "JetBrainsMono-Medium";
const DISPLAY_FAMILY: &str = "display";

/// Corner radius of buttons and fields. Cards use a chamfer instead, see
/// [`widgets::chamfer_card`].
const RADIUS: u8 = 3;

/// The angular display face, for section labels, headings and the wordmark.
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(DISPLAY_FAMILY.into()))
}

/// The monospaced face, for every number so columns line up.
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// The body face.
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Applies fonts, colors and spacing to `ctx` and all its viewports.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_visuals(visuals());
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, body(11.0)),
            (TextStyle::Body, body(14.0)),
            (TextStyle::Button, body(14.0)),
            (TextStyle::Monospace, mono(13.0)),
            (TextStyle::Heading, display(20.0)),
        ]
        .into();
        style.visuals = visuals();

        let spacing = &mut style.spacing;
        spacing.item_spacing = Vec2::new(8.0, 6.0);
        spacing.button_padding = Vec2::new(10.0, 4.0);
        spacing.interact_size.y = 26.0;
        spacing.window_margin = Margin::same(12);
        spacing.menu_margin = Margin::same(8);
        spacing.indent = 16.0;
    });
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    for (name, data) in [
        (
            DISPLAY_FONT,
            &include_bytes!("../../../assets/fonts/ChakraPetch-SemiBold.ttf")[..],
        ),
        (
            BODY_FONT,
            &include_bytes!("../../../assets/fonts/IBMPlexSans-Regular.ttf")[..],
        ),
        (
            MONO_FONT,
            &include_bytes!("../../../assets/fonts/JetBrainsMono-Medium.ttf")[..],
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(data)));
    }

    // egui's own fonts stay as fallbacks: they carry symbols such as ✕, − and ◆.
    let fallbacks = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, BODY_FONT.to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, MONO_FONT.to_owned());
    let mut display_family = vec![DISPLAY_FONT.to_owned(), BODY_FONT.to_owned()];
    display_family.extend(fallbacks);
    fonts
        .families
        .insert(FontFamily::Name(DISPLAY_FAMILY.into()), display_family);
    fonts
}

fn visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::dark();
    let radius = CornerRadius::same(RADIUS);

    visuals.override_text_color = None;
    visuals.weak_text_color = Some(MUTED);
    visuals.hyperlink_color = GOLD;
    visuals.faint_bg_color = Color32::from_rgb(0x18, 0x1E, 0x26);
    visuals.extreme_bg_color = BG;
    visuals.text_edit_bg_color = Some(BG);
    visuals.warn_fg_color = AMBER;
    visuals.error_fg_color = RED;
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0, HAIRLINE);
    visuals.window_corner_radius = CornerRadius::same(4);
    visuals.menu_corner_radius = CornerRadius::same(4);
    visuals.window_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(140),
    };
    visuals.popup_shadow = visuals.window_shadow;
    visuals.selection.bg_fill = GOLD.gamma_multiply(0.28);
    visuals.selection.stroke = Stroke::new(1.0, GOLD);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = PANEL;
    widgets.noninteractive.weak_bg_fill = PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, HAIRLINE);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.noninteractive.corner_radius = radius;

    widgets.inactive.bg_fill = RAISED;
    widgets.inactive.weak_bg_fill = RAISED;
    widgets.inactive.bg_stroke = Stroke::new(1.0, HAIRLINE);
    widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.inactive.corner_radius = radius;

    widgets.hovered.bg_fill = RAISED_HOVER;
    widgets.hovered.weak_bg_fill = RAISED_HOVER;
    widgets.hovered.bg_stroke = Stroke::new(1.0, HAIRLINE_STRONG);
    widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    widgets.hovered.corner_radius = radius;
    widgets.hovered.expansion = 0.0;

    widgets.active.bg_fill = HAIRLINE_STRONG;
    widgets.active.weak_bg_fill = HAIRLINE_STRONG;
    widgets.active.bg_stroke = Stroke::new(1.0, GOLD);
    widgets.active.fg_stroke = Stroke::new(1.5, TEXT);
    widgets.active.corner_radius = radius;
    widgets.active.expansion = 0.0;

    widgets.open.bg_fill = RAISED;
    widgets.open.weak_bg_fill = RAISED;
    widgets.open.bg_stroke = Stroke::new(1.0, HAIRLINE_STRONG);
    widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.open.corner_radius = radius;

    visuals
}
