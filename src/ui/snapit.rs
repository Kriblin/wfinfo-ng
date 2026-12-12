//! Snap-it results: a window with the recognized parts, and labels drawn over the item tiles.

use std::sync::Arc;

use eframe::egui;

use crate::{
    capture::source::CaptureOrigin,
    database::Database,
    inventory::Inventory,
    snapit::{SnapItem, SnapResult},
    ui::{
        overlay::{NEEDED_COLOR, ownership_text},
        state::InventoryState,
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
}

impl SnapItApp {
    pub fn new(database: Arc<Database>, inventory: InventoryState) -> Self {
        Self {
            database,
            inventory,
            capture: None,
            selected: Vec::new(),
            status: None,
        }
    }

    /// Shows a new result, sorted by total value. Parts whose count differs from the inventory
    /// are selected for "Apply to inventory".
    pub fn set_capture(&mut self, mut capture: SnapCapture) {
        capture.result.items.sort_by(|a, b| {
            let total = |item: &SnapItem| item.platinum * item.count as f32;
            total(b).total_cmp(&total(a))
        });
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
        ui.heading("Snap-it");
        let Some(capture) = &self.capture else {
            ui.label("Open the inventory in Warframe and press the Snap-it hotkey (Shift+F12 by default).");
            return;
        };
        let items = &capture.result.items;
        if items.is_empty() {
            ui.label("No prime parts were recognized on the last screenshot.");
            return;
        }

        let snapshot = self.inventory.read(Inventory::clone);
        let (platinum, ducats) = items.iter().fold((0.0, 0), |(plat, ducats), item| {
            (
                plat + item.platinum * item.count as f32,
                ducats + item.ducats * item.count as usize,
            )
        });
        ui.label(format!(
            "{} parts recognized, worth {platinum:.0}p / {ducats}d in total",
            items.len()
        ));
        if let Some(error) = self.inventory.last_error() {
            ui.colored_label(egui::Color32::RED, error);
        }
        ui.separator();

        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(ui.available_height() - 40.0)
            .show(ui, |ui| {
                egui::Grid::new("snapit-results")
                    .striped(true)
                    .num_columns(7)
                    .show(ui, |ui| {
                        for header in ["", "Part", "Found", "Inventory", "Plat", "Total", "Ducats"]
                        {
                            ui.strong(header);
                        }
                        ui.strong("Set");
                        ui.end_row();

                        for (item, selected) in items.iter().zip(self.selected.iter_mut()) {
                            ui.checkbox(selected, "")
                                .on_hover_text("Write the found count to the inventory");
                            ui.label(&item.item_name);
                            ui.label(item.count.to_string());
                            let owned = snapshot.owned(&item.item_name);
                            if owned == item.count {
                                ui.label(owned.to_string());
                            } else {
                                ui.strong(owned.to_string());
                            }
                            ui.label(format!("{:.0}", item.platinum));
                            ui.label(format!("{:.0}", item.platinum * item.count as f32));
                            ui.label(item.ducats.to_string());
                            match snapshot.ownership(&self.database, &item.item_name) {
                                Some(ownership) if ownership.is_needed() => {
                                    ui.colored_label(NEEDED_COLOR, ownership_text(&ownership));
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

        ui.separator();
        ui.horizontal(|ui| {
            let any_selected = self.selected.iter().any(|selected| *selected);
            if ui
                .add_enabled(any_selected, egui::Button::new("Apply to inventory"))
                .on_hover_text("Set the owned count of the checked parts to the found count")
                .clicked()
            {
                let written = self.apply_selected();
                self.status = Some(format!("Updated {written} parts in the inventory."));
                ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
            }
            if let Some(status) = &self.status {
                ui.label(status);
            }
        });
    }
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
        let color = if label.needed {
            NEEDED_COLOR
        } else {
            egui::Color32::WHITE
        };
        let galley =
            painter.layout_no_wrap(label.text.clone(), egui::FontId::proportional(14.0), color);
        let top_left = label.position - egui::vec2(galley.size().x / 2.0, 0.0);
        let background = egui::Rect::from_min_size(top_left, galley.size()).expand(3.0);
        painter.rect_filled(background, 3.0, egui::Color32::from_black_alpha(210));
        painter.galley(top_left, galley, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapit::layout::Rect;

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
    fn results_are_sorted_and_differences_selected() {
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
        assert_eq!(names, ["Afuris Prime Barrel", "Afuris Prime Link"]);
        // The barrel count differs from the inventory, the link count matches.
        assert_eq!(app.selected, [true, false]);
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
