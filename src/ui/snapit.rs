//! Snap-it results: a window with the recognized parts, and labels drawn over the item tiles.

use std::sync::Arc;

use eframe::egui;

use crate::{
    capture::source::CaptureOrigin,
    database::Database,
    inventory::Inventory,
    snapit::SnapResult,
    ui::{
        overlay::ownership_text,
        state::InventoryState,
        theme::{self, Tone, palette, widgets},
    },
};

/// A Snap-it result together with where the screenshot was taken.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapCapture {
    pub result: SnapResult,
    pub origin: CaptureOrigin,
}

/// Window listing the parts of the last Snap-it.
pub struct SnapItApp {
    database: Arc<Database>,
    inventory: InventoryState,
    capture: Option<SnapCapture>,
    /// Rows to write to the inventory, parallel to the items of `capture`.
    selected: Vec<bool>,
    status: Option<String>,
    /// The Snap-it hotkey, shown in the empty state.
    hotkey: String,
}

impl SnapItApp {
    pub fn new(database: Arc<Database>, inventory: InventoryState) -> Self {
        Self {
            database,
            inventory,
            capture: None,
            selected: Vec::new(),
            status: None,
            hotkey: "Shift+F12".to_string(),
        }
    }

    /// Shows `hotkey` as the Snap-it key.
    pub fn with_hotkey(mut self, hotkey: String) -> Self {
        self.hotkey = hotkey;
        self
    }

    /// Shows a new result in screen order, so it can be checked tile by tile against the game.
    /// Parts whose count differs from the inventory are selected for "Apply to inventory".
    pub fn set_capture(&mut self, capture: SnapCapture) {
        self.selected = self.inventory.read(|inventory| {
            capture
                .result
                .items
                .iter()
                .map(|item| inventory.owned(&item.item_name) != item.count)
                .collect()
        });
        self.capture = Some(capture);
        self.status = None;
    }

    pub fn capture(&self) -> Option<&SnapCapture> {
        self.capture.as_ref()
    }

    /// Writes the found counts of the selected parts to the inventory. Returns how many parts
    /// were written.
    fn apply_selected(&mut self) -> usize {
        let Some(capture) = &self.capture else {
            return 0;
        };
        let rows: Vec<(String, u32)> = capture
            .result
            .items
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(item, _)| (item.item_name.clone(), item.count))
            .collect();
        self.inventory.update(|inventory| {
            for (part, count) in &rows {
                inventory.set_owned(part, *count);
            }
        });
        self.selected
            .iter_mut()
            .for_each(|selected| *selected = false);
        rows.len()
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let hint = [(self.hotkey.as_str(), "Snap-it")];
        let Some(capture) = &self.capture else {
            egui::CentralPanel::no_frame()
                .frame(egui::Frame::NONE.inner_margin(20))
                .show(ui, |ui| {
                    title(ui);
                    widgets::empty_state(
                        ui,
                        "No scan yet",
                        "Open the inventory in Warframe, then press the Snap-it key.",
                        &hint,
                    );
                });
            return;
        };
        let items = &capture.result.items;
        if items.is_empty() {
            egui::CentralPanel::no_frame()
                .frame(egui::Frame::NONE.inner_margin(20))
                .show(ui, |ui| {
                    title(ui);
                    widgets::empty_state(
                        ui,
                        "No prime parts recognised",
                        "Make sure the item names are fully visible, then scan again.",
                        &hint,
                    );
                });
            return;
        }

        let snapshot = self.inventory.read(Inventory::clone);
        let (platinum, ducats) = items.iter().fold((0.0, 0), |(plat, ducats), item| {
            (
                plat + item.platinum * item.count as f32,
                ducats + item.ducats * item.count as usize,
            )
        });
        let differs: Vec<bool> = items
            .iter()
            .map(|item| snapshot.owned(&item.item_name) != item.count)
            .collect();
        let differs_count = differs.iter().filter(|differs| **differs).count();
        let selected_count = self.selected.iter().filter(|selected| **selected).count();

        egui::Panel::top("snapit-summary")
            .frame(
                egui::Frame::NONE
                    .fill(palette::BG)
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 16,
                        bottom: 8,
                    }),
            )
            .show(ui, |ui| {
                title(ui);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    widgets::stat_tile(ui, "Parts", items.len().to_string(), Tone::Neutral);
                    widgets::stat_tile(
                        ui,
                        "Worth",
                        format!("{}p", widgets::platinum_text(platinum)),
                        Tone::Value,
                    );
                    widgets::stat_tile(ui, "Ducats", format!("{ducats}d"), Tone::Neutral);
                    widgets::stat_tile(
                        ui,
                        "Differs from inventory",
                        differs_count.to_string(),
                        if differs_count > 0 {
                            Tone::Working
                        } else {
                            Tone::Success
                        },
                    );
                });
                if let Some(error) = self.inventory.last_error()
                    && widgets::banner(ui, Tone::Error, &error)
                {
                    self.inventory.clear_error();
                }
            });

        let mut apply = false;
        egui::Panel::bottom("snapit-actions")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Select").color(palette::MUTED));
                    if ui.add(widgets::quiet_button("All")).clicked() {
                        self.selected
                            .iter_mut()
                            .for_each(|selected| *selected = true);
                    }
                    if ui
                        .add(widgets::quiet_button("Changed"))
                        .on_hover_text("Parts whose found count differs from the inventory")
                        .clicked()
                    {
                        self.selected.clone_from(&differs);
                    }
                    if ui.add(widgets::quiet_button("None")).clicked() {
                        self.selected
                            .iter_mut()
                            .for_each(|selected| *selected = false);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        apply = ui
                            .add_enabled(
                                selected_count > 0,
                                widgets::primary_button(&format!(
                                    "Apply to inventory ({selected_count})"
                                )),
                            )
                            .on_hover_text(
                                "Set the owned count of the checked parts to the found count",
                            )
                            .clicked();
                        if let Some(status) = &self.status {
                            ui.label(egui::RichText::new(status).color(palette::GREEN));
                        }
                    });
                });
            });

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(20, 8)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("snapit-results")
                            .striped(true)
                            .num_columns(8)
                            .spacing([18.0, 6.0])
                            .show(ui, |ui| {
                                for header in [
                                    "",
                                    "PART",
                                    "FOUND",
                                    "INVENTORY",
                                    "PLAT",
                                    "TOTAL",
                                    "DUCATS",
                                    "SET",
                                ] {
                                    ui.label(
                                        egui::RichText::new(header)
                                            .font(theme::display(11.0))
                                            .color(palette::MUTED)
                                            .extra_letter_spacing(1.0),
                                    );
                                }
                                ui.end_row();

                                let number = |value: String| {
                                    egui::RichText::new(value).font(theme::mono(13.0))
                                };
                                for ((item, selected), differs) in
                                    items.iter().zip(self.selected.iter_mut()).zip(&differs)
                                {
                                    ui.checkbox(selected, "")
                                        .on_hover_text("Write the found count to the inventory");
                                    ui.label(&item.item_name);
                                    ui.label(number(item.count.to_string()));
                                    let owned = snapshot.owned(&item.item_name);
                                    if *differs {
                                        ui.label(
                                            number(format!("{owned} → {}", item.count))
                                                .color(palette::AMBER),
                                        )
                                        .on_hover_text("The inventory has a different count");
                                    } else {
                                        ui.label(number(owned.to_string()).color(palette::MUTED));
                                    }
                                    ui.label(number(widgets::platinum_text(item.platinum)));
                                    ui.label(
                                        number(widgets::platinum_text(
                                            item.platinum * item.count as f32,
                                        ))
                                        .color(palette::GOLD),
                                    );
                                    ui.label(number(item.ducats.to_string()));
                                    match snapshot.ownership(&self.database, &item.item_name) {
                                        Some(ownership) if ownership.is_needed() => {
                                            ui.horizontal(|ui| {
                                                widgets::tag(ui, "Needed", Tone::Needed);
                                                ui.label(
                                                    egui::RichText::new(ownership_text(&ownership))
                                                        .color(palette::MUTED),
                                                );
                                            });
                                        }
                                        Some(ownership) => {
                                            ui.weak(ownership_text(&ownership));
                                        }
                                        None => {
                                            ui.label("");
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            });

        if apply {
            let written = self.apply_selected();
            self.status = Some(format!("✓ Updated {written} parts"));
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

/// The window title, in the display face.
fn title(ui: &mut egui::Ui) {
    ui.label(
        egui::RichText::new("SNAP-IT")
            .font(theme::display(20.0))
            .extra_letter_spacing(1.5),
    );
    ui.label(
        egui::RichText::new("Prime parts read from the inventory screen").color(palette::MUTED),
    );
}

/// A value label to draw over one tile, in overlay points.
#[derive(Clone, Debug, PartialEq)]
pub struct TileLabel {
    pub position: egui::Pos2,
    pub text: String,
    pub needed: bool,
}

/// Builds the labels for the tile overlay: one under each recognized name.
pub fn tile_labels(
    capture: &SnapCapture,
    inventory: &Inventory,
    database: &Database,
) -> Vec<TileLabel> {
    let scale = capture.origin.scale.max(0.1);
    capture
        .result
        .items
        .iter()
        .map(|item| TileLabel {
            position: egui::pos2(
                item.rect.center_x() as f32 / scale,
                (item.rect.bottom as f32 + 4.0) / scale,
            ),
            text: format!("{:.0}p · {}d", item.platinum, item.ducats),
            needed: inventory
                .ownership(database, &item.item_name)
                .is_some_and(|ownership| ownership.is_needed()),
        })
        .collect()
}

/// Size and position of the tile overlay window, in points.
pub fn overlay_bounds(capture: &SnapCapture) -> (egui::Pos2, egui::Vec2) {
    let scale = capture.origin.scale.max(0.1);
    (
        egui::pos2(
            capture.origin.x as f32 / scale,
            capture.origin.y as f32 / scale,
        ),
        egui::vec2(
            capture.result.image_width as f32 / scale,
            capture.result.image_height as f32 / scale,
        ),
    )
}

pub fn draw_tile_labels(ui: &mut egui::Ui, labels: &[TileLabel]) {
    let painter = ui.painter();
    for label in labels {
        let (color, stroke) = if label.needed {
            (palette::CYAN, egui::Stroke::new(1.0, palette::CYAN))
        } else {
            (
                palette::TEXT,
                egui::Stroke::new(1.0, palette::HAIRLINE_STRONG),
            )
        };
        let galley = painter.layout_no_wrap(label.text.clone(), theme::mono(13.0), color);
        let top_left = label.position - egui::vec2(galley.size().x / 2.0, 0.0);
        let background =
            egui::Rect::from_min_size(top_left, galley.size()).expand2(egui::vec2(6.0, 3.0));
        painter.add(widgets::chamfer_shape(
            background,
            palette::OVERLAY_FILL,
            stroke,
        ));
        painter.galley(top_left, galley, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapit::{SnapItem, layout::Rect};

    fn item(name: &str, count: u32, platinum: f32) -> SnapItem {
        SnapItem {
            item_name: name.to_string(),
            set_name: String::new(),
            count,
            rect: Rect {
                left: 100,
                top: 800,
                right: 240,
                bottom: 830,
            },
            platinum,
            ducats: 45,
        }
    }

    fn capture(items: Vec<SnapItem>, scale: f32) -> SnapCapture {
        SnapCapture {
            result: SnapResult {
                items,
                theme: crate::theme::Theme::Equinox,
                image_width: 1920,
                image_height: 1080,
            },
            origin: CaptureOrigin {
                x: 200,
                y: 100,
                scale,
            },
        }
    }

    fn app(inventory: InventoryState) -> SnapItApp {
        SnapItApp::new(
            Arc::new(Database::load_test_data().expect("Failed to load database")),
            inventory,
        )
    }

    #[test]
    fn results_keep_screen_order_and_differences_are_selected() {
        let inventory = InventoryState::in_memory(Inventory::default());
        inventory.update(|inventory| inventory.set_owned("Afuris Prime Link", 1));
        let mut app = app(inventory);

        app.set_capture(capture(
            vec![
                item("Afuris Prime Link", 1, 5.0),
                item("Afuris Prime Barrel", 2, 10.0),
            ],
            1.0,
        ));

        let names: Vec<_> = app
            .capture()
            .unwrap()
            .result
            .items
            .iter()
            .map(|i| i.item_name.as_str())
            .collect();
        assert_eq!(names, ["Afuris Prime Link", "Afuris Prime Barrel"]);
        // The link count matches the inventory, the barrel count differs.
        assert_eq!(app.selected, [false, true]);
    }

    #[test]
    fn apply_writes_only_selected_parts_in_one_update() {
        let inventory = InventoryState::in_memory(Inventory::default());
        let mut app = app(inventory.clone());
        app.set_capture(capture(
            vec![
                item("Afuris Prime Barrel", 2, 10.0),
                item("Afuris Prime Link", 3, 5.0),
            ],
            1.0,
        ));
        app.selected = vec![true, false];

        assert_eq!(app.apply_selected(), 1);
        assert_eq!(inventory.revision(), 1);
        inventory.read(|inventory| {
            assert_eq!(inventory.owned("Afuris Prime Barrel"), 2);
            assert_eq!(inventory.owned("Afuris Prime Link"), 0);
        });
        assert_eq!(app.selected, [false, false]);
    }

    #[test]
    fn labels_and_bounds_use_the_scale_factor() {
        let db = Database::load_test_data().expect("Failed to load database");
        let capture = capture(vec![item("Afuris Prime Barrel", 2, 10.0)], 2.0);

        let labels = tile_labels(&capture, &Inventory::default(), &db);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].position, egui::pos2(85.0, 417.0));
        assert_eq!(labels[0].text, "10p · 45d");
        assert!(labels[0].needed);

        let (position, size) = overlay_bounds(&capture);
        assert_eq!(position, egui::pos2(100.0, 50.0));
        assert_eq!(size, egui::vec2(960.0, 540.0));
    }
}
