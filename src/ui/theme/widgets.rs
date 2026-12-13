//! Building blocks shared by all windows.

use eframe::egui::{
    self, Color32, InnerResponse, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind,
    Ui, Vec2, text::LayoutJob,
};

use super::{body, display, mono, palette::*};
use crate::ui::state::{ScanStage, StatusView};

/// Size of the cut corners of cards and pills.
pub const CHAMFER: f32 = 7.0;

/// The outline of a rectangle with its top-left and bottom-right corners cut off.
pub fn chamfer_points(rect: Rect, cut: f32) -> Vec<Pos2> {
    let cut = cut.min(rect.width() / 2.0).min(rect.height() / 2.0);
    vec![
        Pos2::new(rect.left() + cut, rect.top()),
        rect.right_top(),
        Pos2::new(rect.right(), rect.bottom() - cut),
        Pos2::new(rect.right() - cut, rect.bottom()),
        rect.left_bottom(),
        Pos2::new(rect.left(), rect.top() + cut),
    ]
}

/// A chamfered shape filling `rect`.
pub fn chamfer_shape(rect: Rect, fill: Color32, stroke: Stroke) -> Shape {
    Shape::convex_polygon(chamfer_points(rect, CHAMFER), fill, stroke)
}

/// How a [`chamfer_card`] looks.
#[derive(Clone, Copy, Debug)]
pub struct CardStyle {
    pub fill: Color32,
    pub stroke: Stroke,
    /// Draws a short, thick tab in this color along the top edge.
    pub accent: Option<Color32>,
    pub margin: f32,
}

impl Default for CardStyle {
    fn default() -> Self {
        Self {
            fill: RAISED,
            stroke: Stroke::new(1.0, HAIRLINE),
            accent: None,
            margin: 10.0,
        }
    }
}

impl CardStyle {
    /// A card outlined in `color`, with a tab of the same color.
    pub fn highlighted(color: Color32) -> Self {
        Self {
            stroke: Stroke::new(1.5, color),
            accent: Some(color),
            ..Self::default()
        }
    }

    pub fn fill(mut self, fill: Color32) -> Self {
        self.fill = fill;
        self
    }

    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin;
        self
    }
}

/// A card with chamfered corners, sized to its contents.
pub fn chamfer_card<R>(
    ui: &mut Ui,
    style: CardStyle,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let background = ui.painter().add(Shape::Noop);
    // Cards stack their contents, even inside a horizontal row of cards.
    let inner = egui::Frame::NONE.inner_margin(style.margin).show(ui, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Min), add_contents)
            .inner
    });
    let rect = inner.response.rect;
    ui.painter()
        .set(background, chamfer_shape(rect, style.fill, style.stroke));
    if let Some(accent) = style.accent {
        let y = rect.top() + 1.0;
        let start = rect.left() + CHAMFER + 2.0;
        ui.painter().line_segment(
            [Pos2::new(start, y), Pos2::new(start + 28.0, y)],
            Stroke::new(3.0, accent),
        );
    }
    inner
}

/// An uppercase label in the display face, followed by a hairline to the right edge.
pub fn section_label(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(text.to_uppercase())
                .font(display(12.0))
                .color(MUTED)
                .extra_letter_spacing(1.5),
        );
        let rect = ui.available_rect_before_wrap();
        let y = rect.center().y;
        if rect.width() > 8.0 {
            ui.painter().hline(
                (rect.left() + 4.0)..=rect.right(),
                y,
                Stroke::new(1.0, HAIRLINE),
            );
        }
    });
}

/// The text color of a tone: neutral tones use the normal text color.
fn text_color(tone: Tone) -> Color32 {
    match tone {
        Tone::Neutral => TEXT,
        tone => tone.color(),
    }
}

/// A small metric: label above, a large monospaced value below.
pub fn stat_tile(ui: &mut Ui, label: &str, value: impl Into<String>, tone: Tone) -> Response {
    chamfer_card(ui, CardStyle::default().margin(10.0), |ui| {
        ui.set_min_width(130.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new(label.to_uppercase())
                .font(display(11.0))
                .color(MUTED)
                .extra_letter_spacing(1.0),
        );
        ui.label(
            RichText::new(value.into())
                .font(mono(20.0))
                .color(text_color(tone)),
        );
    })
    .response
}

/// A compact outlined chip, such as `NEEDED` or `READY`.
pub fn tag(ui: &mut Ui, text: &str, tone: Tone) -> Response {
    let color = text_color(tone);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_uppercase(), display(11.0), color);
    let padding = Vec2::new(6.0, 2.0);
    let (rect, response) = ui.allocate_exact_size(galley.size() + 2.0 * padding, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 2, color.gamma_multiply(0.14));
        painter.rect_stroke(
            rect,
            2,
            Stroke::new(1.0, color.gamma_multiply(0.7)),
            StrokeKind::Inside,
        );
        painter.galley(rect.min + padding, galley, color);
    }
    response
}

/// A keyboard key, such as `F12`.
pub fn keycap(ui: &mut Ui, key: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(key.to_owned(), mono(12.0), TEXT);
    let padding = Vec2::new(6.0, 2.0);
    let size = galley.size() + 2.0 * padding + Vec2::new(0.0, 2.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 3, HAIRLINE_STRONG);
        painter.rect_filled(
            Rect::from_min_max(rect.min, rect.max - Vec2::new(0.0, 2.0)),
            3,
            RAISED,
        );
        painter.rect_stroke(
            rect,
            3,
            Stroke::new(1.0, HAIRLINE_STRONG),
            StrokeKind::Inside,
        );
        painter.galley(rect.min + padding, galley, TEXT);
    }
    response
}

/// A hotkey as written in the config, with its modifiers capitalised: `shift+F12` → `Shift+F12`.
pub fn hotkey_label(hotkey: &str) -> String {
    hotkey
        .split('+')
        .map(|key| {
            let key = key.trim();
            let mut chars = key.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// A keycap followed by what the key does.
pub fn hotkey_hint(ui: &mut Ui, key: &str, action: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        keycap(ui, &hotkey_label(key));
        ui.label(RichText::new(action).color(MUTED));
    });
}

/// A row of joined buttons, exactly one of which is selected. Returns true if it changed.
pub fn segmented<T: PartialEq + Clone>(
    ui: &mut Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let height = ui.spacing().interact_size.y - 2.0;
        let count = options.len();
        for (index, (value, label)) in options.iter().enumerate() {
            let selected = current == value;
            let color = if selected { GOLD } else { MUTED };
            let galley = ui
                .painter()
                .layout_no_wrap(label.to_string(), body(13.0), color);
            let width = galley.size().x + 20.0;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
            if response.clicked() && !selected {
                *current = value.clone();
                changed = true;
            }
            if ui.is_rect_visible(rect) {
                let corner = egui::CornerRadius {
                    nw: if index == 0 { 3 } else { 0 },
                    sw: if index == 0 { 3 } else { 0 },
                    ne: if index + 1 == count { 3 } else { 0 },
                    se: if index + 1 == count { 3 } else { 0 },
                };
                let fill = if selected {
                    GOLD.gamma_multiply(0.16)
                } else if response.hovered() {
                    RAISED_HOVER
                } else {
                    RAISED
                };
                let painter = ui.painter();
                painter.rect_filled(rect, corner, fill);
                painter.rect_stroke(
                    rect,
                    corner,
                    Stroke::new(1.0, if selected { GOLD } else { HAIRLINE }),
                    StrokeKind::Inside,
                );
                let text_pos = rect.center() - galley.size() / 2.0;
                let text_color = if response.hovered() && !selected {
                    TEXT
                } else {
                    color
                };
                painter.galley(text_pos, galley, text_color);
            }
        }
    });
    changed
}

/// A full-width message with a colored edge. Returns true when the user dismissed it.
pub fn banner(ui: &mut Ui, tone: Tone, text: &str) -> bool {
    let color = text_color(tone);
    let mut dismissed = false;
    let inner = egui::Frame::NONE
        .fill(color.gamma_multiply(0.10))
        .inner_margin(egui::Margin {
            left: 12,
            right: 6,
            top: 6,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    dismissed = ui
                        .add(egui::Button::new(RichText::new("✕").color(MUTED)).frame(false))
                        .on_hover_text("Dismiss")
                        .clicked();
                });
            });
        });
    let rect = inner.response.rect;
    ui.painter().line_segment(
        [rect.left_top(), rect.left_bottom()],
        Stroke::new(3.0, color),
    );
    dismissed
}

/// Formats platinum without a needless `.0`.
pub fn platinum_text(platinum: f32) -> String {
    if platinum.fract().abs() < 0.05 {
        format!("{platinum:.0}")
    } else {
        format!("{platinum:.1}")
    }
}

/// A monospaced number with a smaller, muted unit, such as `45p`.
pub fn amount_job(value: &str, unit: &str, size: f32, color: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(value, 0.0, egui::TextFormat::simple(mono(size), color));
    job.append(
        unit,
        1.0,
        egui::TextFormat {
            valign: egui::Align::BOTTOM,
            ..egui::TextFormat::simple(mono((size * 0.62).max(10.0)), MUTED)
        },
    );
    job
}

/// A platinum amount, such as `45p`.
pub fn platinum(ui: &mut Ui, platinum: f32, size: f32, color: Color32) -> Response {
    ui.label(amount_job(&platinum_text(platinum), "p", size, color))
}

/// A ducat amount, such as `45d`.
pub fn ducats(ui: &mut Ui, ducats: usize, size: f32, color: Color32) -> Response {
    ui.label(amount_job(&ducats.to_string(), "d", size, color))
}

/// The main action of a view: gold fill, dark text.
pub fn primary_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).color(ON_GOLD).strong())
        .fill(GOLD)
        .stroke(Stroke::NONE)
}

/// A destructive action: red text on the normal button fill.
pub fn danger_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).color(RED))
}

/// A frameless button for navigation and secondary actions.
pub fn quiet_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_owned()).color(TEXT)).frame_when_inactive(false)
}

/// An on/off switch. Returns the response of the switch, which reports `changed()`.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let size = Vec2::new(30.0, 16.0);
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        if ui.is_rect_visible(rect) {
            let t = ui.ctx().animate_bool_responsive(response.id, *on);
            let fill = if *on { GOLD.gamma_multiply(0.30) } else { BG };
            let stroke = if *on { GOLD } else { HAIRLINE_STRONG };
            let painter = ui.painter();
            painter.rect_filled(rect, 8, fill);
            painter.rect_stroke(rect, 8, Stroke::new(1.0, stroke), StrokeKind::Inside);
            let x = egui::lerp((rect.left() + 8.0)..=(rect.right() - 8.0), t);
            painter.circle_filled(
                Pos2::new(x, rect.center().y),
                5.0,
                if *on { GOLD } else { MUTED },
            );
        }
        let label = ui.add(egui::Label::new(label).sense(Sense::click()));
        if label.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
}

/// A centered message for an empty view, with optional hotkey hints.
pub fn empty_state(ui: &mut Ui, title: &str, text: &str, hints: &[(&str, &str)]) {
    ui.vertical_centered(|ui| {
        ui.add_space(24.0);
        ui.label(
            RichText::new(title.to_uppercase())
                .font(display(15.0))
                .color(TEXT)
                .extra_letter_spacing(1.5),
        );
        ui.add_space(4.0);
        ui.label(RichText::new(text).color(MUTED));
        if !hints.is_empty() {
            ui.add_space(10.0);
            // Center a row of hints by measuring it first.
            let width: f32 = hints.len() as f32 * 150.0;
            ui.allocate_ui_with_layout(
                Vec2::new(width.min(ui.available_width()), 24.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    for (key, action) in hints {
                        hotkey_hint(ui, key, action);
                        ui.add_space(12.0);
                    }
                },
            );
        }
        ui.add_space(24.0);
    });
}

/// One segment per part: filled when the part is complete.
pub fn parts_bar(ui: &mut Ui, complete: &[bool], width: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 5.0), Sense::hover());
    if ui.is_rect_visible(rect) && !complete.is_empty() {
        let gap = 3.0;
        let count = complete.len() as f32;
        let segment = ((rect.width() - gap * (count - 1.0)) / count).max(1.0);
        for (index, done) in complete.iter().enumerate() {
            let left = rect.left() + index as f32 * (segment + gap);
            let part = Rect::from_min_size(Pos2::new(left, rect.top()), Vec2::new(segment, 5.0));
            ui.painter()
                .rect_filled(part, 1, if *done { color } else { HAIRLINE_STRONG });
        }
    }
    response
}

/// The glyph of a status: a spinner while scanning, otherwise its symbol.
fn status_glyph(ui: &mut Ui, view: &StatusView, size: f32) {
    let color = text_color(view.tone);
    if view.stage == ScanStage::Scanning {
        ui.add(egui::Spinner::new().size(size).color(color));
    } else {
        ui.label(RichText::new(view.glyph).font(body(size)).color(color));
    }
}

/// A status label in the display face, colored by tone.
fn status_label(view: &StatusView, size: f32) -> RichText {
    RichText::new(&view.label)
        .font(display(size))
        .color(text_color(view.tone))
        .extra_letter_spacing(1.2)
}

/// A thin bar at the bottom of `rect` showing how much selection time is left.
fn countdown_line(ui: &Ui, rect: Rect, remaining: f32, color: Color32) {
    let y = rect.bottom() - 2.0;
    let left = rect.left() + CHAMFER;
    let right = rect.right() - CHAMFER;
    let painter = ui.painter();
    painter.hline(left..=right, y, Stroke::new(2.0, HAIRLINE));
    let end = egui::lerp(left..=right, remaining.clamp(0.0, 1.0));
    painter.hline(left..=end, y, Stroke::new(2.0, color));
}

/// The compact status shown over the game: glyph, label, detail and the selection countdown.
pub fn status_pill(ui: &mut Ui, view: &StatusView) {
    let color = text_color(view.tone);
    let style = CardStyle {
        fill: OVERLAY_FILL,
        stroke: Stroke::new(1.0, color.gamma_multiply(0.8)),
        accent: None,
        margin: 7.0,
    };
    let inner = chamfer_card(ui, style, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            status_glyph(ui, view, 13.0);
            ui.label(status_label(view, 13.0));
            ui.add(
                egui::Label::new(RichText::new(&view.detail).font(body(12.0)).color(MUTED))
                    .truncate(),
            );
        });
    });
    if let Some(remaining) = view.countdown {
        countdown_line(ui, inner.response.rect, remaining, color);
    }
}

/// The detection pipeline for the main window: each step lights up as detection reaches it.
pub fn status_pipeline(ui: &mut Ui, view: &StatusView) {
    const STEPS: [(ScanStage, &str); 4] = [
        (ScanStage::Waiting, "WATCH"),
        (ScanStage::Screen, "SCREEN"),
        (ScanStage::Scanning, "SCAN"),
        (ScanStage::Result, "RESULT"),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (index, (stage, name)) in STEPS.iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new("›").color(HAIRLINE_STRONG));
            }
            let active = *stage == view.stage;
            let color = if active {
                text_color(view.tone)
            } else if *stage < view.stage {
                MUTED
            } else {
                HAIRLINE_STRONG
            };
            let galley = ui
                .painter()
                .layout_no_wrap(name.to_string(), display(11.0), color);
            let padding = Vec2::new(6.0, 2.0);
            let (rect, _) = ui.allocate_exact_size(galley.size() + 2.0 * padding, Sense::hover());
            if active {
                ui.painter()
                    .rect_filled(rect, 2, color.gamma_multiply(0.14));
            }
            ui.painter().galley(rect.min + padding, galley, color);
        }
        ui.add_space(8.0);
        status_glyph(ui, view, 12.0);
        ui.label(status_label(view, 12.0));
        ui.add(egui::Label::new(RichText::new(&view.detail).color(MUTED)).truncate())
            .on_hover_text(&view.detail);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chamfer_cuts_two_corners() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 40.0));
        let points = chamfer_points(rect, 7.0);
        assert_eq!(points.len(), 6);
        assert!(points.contains(&rect.right_top()));
        assert!(points.contains(&rect.left_bottom()));
        assert!(!points.contains(&rect.left_top()));
        assert!(!points.contains(&rect.right_bottom()));
    }

    #[test]
    fn chamfer_never_exceeds_half_the_rect() {
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(10.0, 6.0));
        let points = chamfer_points(rect, 7.0);
        assert_eq!(points[0], Pos2::new(3.0, 0.0));
    }

    #[test]
    fn hotkey_label_capitalises_modifiers() {
        assert_eq!(hotkey_label("shift+F12"), "Shift+F12");
        assert_eq!(hotkey_label("ctrl + alt+f9"), "Ctrl+Alt+F9");
        assert_eq!(hotkey_label("F12"), "F12");
    }

    #[test]
    fn platinum_text_drops_whole_decimals() {
        assert_eq!(platinum_text(45.0), "45");
        assert_eq!(platinum_text(12.5), "12.5");
        assert_eq!(platinum_text(0.0), "0");
    }
}
