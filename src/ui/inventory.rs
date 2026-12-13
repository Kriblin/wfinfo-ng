use std::sync::Arc;

use eframe::egui;

use crate::{
    database::{Database, PrimeSet},
    inventory::Inventory,
    models::item::EquipmentType,
    ui::state::InventoryState,
};

/// Width of one set card in the grid view, including its frame.
const CARD_WIDTH: f32 = 230.0;
/// Inner margin plus stroke on both sides of a card frame.
const CARD_CHROME: f32 = 18.0;
const MARKET_ITEM_URL: &str = "https://warframe.market/items/";
const READY_COLOR: egui::Color32 = egui::Color32::from_rgb(0, 200, 255);

/// Window for tracking owned prime parts and mastered sets.
pub struct InventoryApp {
    database: Arc<Database>,
    inventory: InventoryState,
    filter: InventoryFilter,
    view: ViewMode,
    /// Name of the set shown in the detail pane.
    selected: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ViewMode {
    #[default]
    Grid,
    List,
}

/// Which sets to show by how many of their parts are owned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Completion {
    #[default]
    All,
    /// Every part of the set is owned.
    Complete,
    /// At least one part is still missing.
    Incomplete,
}

#[derive(Clone, Debug, Default)]
struct InventoryFilter {
    search: String,
    item_type: Option<EquipmentType>,
    completion: Completion,
    hide_mastered: bool,
    only_vaulted: bool,
}

impl InventoryFilter {
    fn matches(&self, set: &PrimeSet, inventory: &Inventory) -> bool {
        if self
            .item_type
            .is_some_and(|item_type| item_type != set.item_type)
        {
            return false;
        }
        if self.hide_mastered && inventory.is_mastered(&set.name) {
            return false;
        }
        if self.only_vaulted && !set.vaulted {
            return false;
        }
        if self.completion != Completion::All {
            let (complete, total) = inventory.set_progress(set);
            let is_complete = complete >= total;
            if is_complete != (self.completion == Completion::Complete) {
                return false;
            }
        }

        let search = self.search.trim().to_lowercase();
        search.is_empty()
            || set.name.to_lowercase().contains(&search)
            || set
                .parts
                .iter()
                .any(|part| part.name.to_lowercase().contains(&search))
    }
}

/// A change requested by the UI, applied after drawing so the inventory is not locked meanwhile.
enum Change {
    Adjust(String, i64),
    SetOwned(String, u32),
    Mastered(String, bool),
}

impl InventoryApp {
    pub fn new(database: Arc<Database>, inventory: InventoryState) -> Self {
        Self {
            database,
            inventory,
            filter: InventoryFilter::default(),
            view: ViewMode::default(),
            selected: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let snapshot = self.inventory.read(Inventory::clone);
        let database = self.database.clone();
        let mut changes = Vec::new();

        ui.heading("Prime Inventory");
        if let Some(path) = self.inventory.path() {
            ui.weak(format!("Saved to {}", path.display()));
        } else {
            ui.weak("Not saved: the inventory file could not be read.");
        }
        if let Some(error) = self.inventory.last_error() {
            ui.colored_label(egui::Color32::RED, error);
        }

        self.draw_summary(ui, &snapshot);
        ui.separator();
        self.draw_filters(ui);
        ui.separator();

        egui::Panel::right("inventory-detail")
            .resizable(true)
            .default_size(360.0)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("inventory-detail-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let selected = self
                            .selected
                            .as_deref()
                            .and_then(|name| database.sets().iter().find(|set| set.name == name));
                        match selected {
                            Some(set) => draw_set_detail(ui, set, &snapshot, &mut changes),
                            None => {
                                ui.weak("Select a set to see and edit its parts.");
                            }
                        }
                    });
            });

        // Scroll both ways so a wide list scrolls instead of spilling under the detail pane.
        egui::ScrollArea::both()
            .id_salt("inventory-sets-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut any_shown = false;
                for item_type in EquipmentType::ALL {
                    let sets: Vec<&PrimeSet> = database
                        .sets()
                        .iter()
                        .filter(|set| set.item_type == item_type)
                        .filter(|set| self.filter.matches(set, &snapshot))
                        .collect();
                    if sets.is_empty() {
                        continue;
                    }
                    any_shown = true;

                    egui::CollapsingHeader::new(format!("{} ({})", item_type.label(), sets.len()))
                        .id_salt(("inventory-type", item_type.label()))
                        .default_open(true)
                        .show(ui, |ui| match self.view {
                            ViewMode::Grid => draw_set_grid(
                                ui,
                                &sets,
                                &snapshot,
                                &mut self.selected,
                                &mut changes,
                            ),
                            ViewMode::List => draw_set_list(
                                ui,
                                item_type,
                                &sets,
                                &snapshot,
                                &mut self.selected,
                                &mut changes,
                            ),
                        });
                }
                if !any_shown {
                    ui.label("No sets match the current filters.");
                }
            });

        if !changes.is_empty() {
            self.inventory.update(|inventory| {
                for change in changes {
                    match change {
                        Change::Adjust(part, delta) => inventory.adjust(&part, delta),
                        Change::SetOwned(part, count) => inventory.set_owned(&part, count),
                        Change::Mastered(set, mastered) => inventory.set_mastered(&set, mastered),
                    }
                }
            });
            // Let the main window refresh the owned counts it shows for the last capture.
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn draw_summary(&self, ui: &mut egui::Ui, inventory: &Inventory) {
        let sets = self.database.sets();
        let mastered = sets
            .iter()
            .filter(|set| inventory.is_mastered(&set.name))
            .count();
        let buildable = sets
            .iter()
            .filter(|set| {
                let (complete, total) = inventory.set_progress(set);
                complete == total && !inventory.is_mastered(&set.name)
            })
            .count();
        let (platinum, ducats) = inventory.owned_value(&self.database);

        ui.horizontal(|ui| {
            ui.label(format!("Mastered: {mastered}/{}", sets.len()));
            ui.separator();
            ui.label(format!("Ready to build: {buildable}"));
            ui.separator();
            ui.label(format!("Owned parts worth {platinum:.0}p / {ducats}d"));
        });
    }

    fn draw_filters(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter.search)
                    .hint_text("set or part name")
                    .desired_width(180.0),
            );
            if !self.filter.search.is_empty() && ui.small_button("✕").clicked() {
                self.filter.search.clear();
            }

            egui::ComboBox::from_id_salt("inventory-type-filter")
                .selected_text(self.filter.item_type.map_or("All types", |t| t.label()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.item_type, None, "All types");
                    for item_type in EquipmentType::ALL {
                        ui.selectable_value(
                            &mut self.filter.item_type,
                            Some(item_type),
                            item_type.label(),
                        );
                    }
                });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut self.view, ViewMode::List, "List");
                ui.selectable_value(&mut self.view, ViewMode::Grid, "Grid");
                ui.label("View:");
            });
        });
        ui.horizontal(|ui| {
            ui.label("Sets:");
            ui.selectable_value(&mut self.filter.completion, Completion::All, "All");
            ui.selectable_value(
                &mut self.filter.completion,
                Completion::Complete,
                "Complete",
            )
            .on_hover_text("Every part of the set is owned");
            ui.selectable_value(
                &mut self.filter.completion,
                Completion::Incomplete,
                "Incomplete",
            );
            ui.separator();
            ui.checkbox(&mut self.filter.hide_mastered, "Hide mastered");
            ui.checkbox(&mut self.filter.only_vaulted, "Only vaulted");
        });
    }
}

/// Lays the sets out as cards, as many per row as fit the available width.
fn draw_set_grid(
    ui: &mut egui::Ui,
    sets: &[&PrimeSet],
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    let spacing = ui.spacing().item_spacing.x;
    let columns = ((ui.available_width() + spacing) / (CARD_WIDTH + spacing))
        .floor()
        .max(1.0) as usize;
    for row in sets.chunks(columns) {
        ui.horizontal_top(|ui| {
            for set in row {
                draw_set_card(ui, set, inventory, selected, changes);
            }
        });
    }
}

fn draw_set_card(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    let (complete, total) = inventory.set_progress(set);
    let ready = complete == total;
    let mut mastered = inventory.is_mastered(&set.name);
    let is_selected = selected.as_deref() == Some(set.name.as_str());

    let mut frame = egui::Frame::group(ui.style()).inner_margin(8.0);
    if is_selected {
        frame = frame.stroke(ui.visuals().selection.stroke);
    }

    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(("inventory-card", &set.name))
                // The card sits in a horizontal row; its own content stacks vertically.
                .layout(egui::Layout::top_down(egui::Align::Min))
                .sense(egui::Sense::click()),
            |ui| {
                frame.show(ui, |ui| {
                    let inner_width = CARD_WIDTH - CARD_CHROME;
                    ui.set_width(inner_width);
                    ui.horizontal(|ui| {
                        if mastered_checkbox(ui, &mut mastered) {
                            changes.push(Change::Mastered(set.name.clone(), mastered));
                        }
                        ui.add(
                            egui::Label::new(set_name_text(set, mastered, ready))
                                .selectable(false)
                                .truncate(),
                        );
                    });
                    ui.add(
                        egui::ProgressBar::new(progress_fraction(complete, total))
                            .desired_width(inner_width)
                            .text(format!("{complete}/{total} parts")),
                    );
                    ui.horizontal(|ui| {
                        if let Some(platinum) = set.platinum {
                            ui.label(format!("{platinum:.0}p"));
                        }
                        if set.vaulted {
                            ui.weak("vaulted");
                        }
                        if ready && !mastered {
                            ui.colored_label(READY_COLOR, "Ready");
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            market_link(ui, &set.name);
                        });
                    });
                });
            },
        )
        .response;

    if response.clicked() {
        *selected = Some(set.name.clone());
    }
}

/// Shows the sets as a compact table, one row per set.
fn draw_set_list(
    ui: &mut egui::Ui,
    item_type: EquipmentType,
    sets: &[&PrimeSet],
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    egui::Grid::new(("inventory-list", item_type.label()))
        .striped(true)
        .num_columns(7)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            ui.strong("");
            ui.strong("Set");
            ui.strong("Parts");
            ui.strong("Plat");
            ui.strong("");
            ui.strong("Status");
            ui.strong("");
            ui.end_row();

            for set in sets {
                let (complete, total) = inventory.set_progress(set);
                let ready = complete == total;
                let mut mastered = inventory.is_mastered(&set.name);
                let is_selected = selected.as_deref() == Some(set.name.as_str());

                if mastered_checkbox(ui, &mut mastered) {
                    changes.push(Change::Mastered(set.name.clone(), mastered));
                }
                if ui
                    .selectable_label(is_selected, set_name_text(set, mastered, ready))
                    .clicked()
                {
                    *selected = Some(set.name.clone());
                }
                ui.label(format!("{complete}/{total}"));
                ui.label(
                    set.platinum
                        .map_or_else(|| "–".to_string(), |platinum| format!("{platinum:.0}p")),
                );
                if set.vaulted {
                    ui.weak("vaulted");
                } else {
                    ui.label("");
                }
                if mastered {
                    ui.weak("Mastered");
                } else if ready {
                    ui.colored_label(READY_COLOR, "Ready to build");
                } else {
                    ui.label("");
                }
                market_link(ui, &set.name);
                ui.end_row();
            }
        });
}

/// The selected set with its parts and their owned counts.
fn draw_set_detail(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    changes: &mut Vec<Change>,
) {
    let (complete, total) = inventory.set_progress(set);
    let mut mastered = inventory.is_mastered(&set.name);

    ui.heading(&set.name);
    ui.horizontal_wrapped(|ui| {
        if ui.checkbox(&mut mastered, "Mastered").changed() {
            changes.push(Change::Mastered(set.name.clone(), mastered));
        }
        ui.weak(format!("{complete}/{total} parts"));
        if let Some(platinum) = set.platinum {
            ui.weak(format!("{platinum:.0}p"));
        }
        if set.vaulted {
            ui.weak("vaulted");
        }
        market_link(ui, &set.name);
    });
    ui.add(egui::ProgressBar::new(progress_fraction(complete, total)));
    ui.separator();

    egui::Grid::new(("inventory-parts", &set.name))
        .striped(true)
        .num_columns(6)
        .show(ui, |ui| {
            ui.strong("Part");
            ui.strong("Owned");
            ui.strong("Plat");
            ui.strong("Ducats");
            ui.strong("");
            ui.strong("");
            ui.end_row();

            for part in &set.parts {
                let owned = inventory.owned(&part.name);
                let label = egui::RichText::new(&part.name);
                if owned >= part.required {
                    ui.label(label);
                } else {
                    ui.label(label.strong());
                }

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(owned > 0, egui::Button::new("−").small())
                        .clicked()
                    {
                        changes.push(Change::Adjust(part.name.clone(), -1));
                    }
                    let mut count = owned;
                    if ui
                        .add(egui::DragValue::new(&mut count).range(0..=999))
                        .changed()
                    {
                        changes.push(Change::SetOwned(part.name.clone(), count));
                    }
                    if ui.small_button("+").clicked() {
                        changes.push(Change::Adjust(part.name.clone(), 1));
                    }
                    ui.weak(format!("/ {}", part.required));
                });

                ui.label(format!("{:.0}", part.platinum));
                ui.label(part.ducats.to_string());
                if part.vaulted {
                    ui.weak("vaulted");
                } else {
                    ui.label("");
                }
                market_link(ui, &part.drop_name);
                ui.end_row();
            }
        });
}

/// Returns true when the checkbox was toggled.
fn mastered_checkbox(ui: &mut egui::Ui, mastered: &mut bool) -> bool {
    ui.checkbox(mastered, "")
        .on_hover_text("Mastered")
        .changed()
}

fn set_name_text(set: &PrimeSet, mastered: bool, ready: bool) -> egui::RichText {
    let name = egui::RichText::new(&set.name);
    if mastered {
        name.weak()
    } else if ready {
        name.strong()
    } else {
        name
    }
}

fn progress_fraction(complete: usize, total: usize) -> f32 {
    if total == 0 {
        0.0
    } else {
        complete as f32 / total as f32
    }
}

fn market_link(ui: &mut egui::Ui, item_name: &str) {
    ui.hyperlink_to("Market", market_url(item_name))
        .on_hover_text("Open on warframe.market to place a sell order");
}

/// The warframe.market page of an item, e.g. "Titania Prime Set" →
/// `https://warframe.market/items/titania_prime_set`.
fn market_url(item_name: &str) -> String {
    let cleaned: String = item_name
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '\'' | '&' | '(' | ')'))
        .collect();
    let slug = cleaned.split_whitespace().collect::<Vec<_>>().join("_");
    format!("{MARKET_ITEM_URL}{slug}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn afuris(db: &Database) -> &PrimeSet {
        db.set_for_part("Afuris Prime Barrel").unwrap().0
    }

    #[test]
    fn filter_matches_set_and_part_names() {
        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = Inventory::default();
        let set = afuris(&db);

        let mut filter = InventoryFilter {
            search: "afuris".to_string(),
            ..Default::default()
        };
        assert!(filter.matches(set, &inventory));

        filter.search = "prime link".to_string();
        assert!(filter.matches(set, &inventory));

        filter.search = "titania".to_string();
        assert!(!filter.matches(set, &inventory));
    }

    #[test]
    fn filter_respects_type_mastered_and_incomplete() {
        let db = Database::load_test_data().expect("Failed to load database");
        let set = afuris(&db);
        let mut inventory = Inventory::default();

        let filter = InventoryFilter {
            item_type: Some(EquipmentType::Warframes),
            ..Default::default()
        };
        assert!(!filter.matches(set, &inventory));

        let filter = InventoryFilter {
            hide_mastered: true,
            completion: Completion::Incomplete,
            ..Default::default()
        };
        assert!(filter.matches(set, &inventory));

        inventory.set_mastered(&set.name, true);
        assert!(!filter.matches(set, &inventory));

        inventory.set_mastered(&set.name, false);
        for part in &set.parts {
            inventory.set_owned(&part.name, part.required);
        }
        assert!(!filter.matches(set, &inventory));
    }

    #[test]
    fn complete_filter_only_shows_fully_owned_sets() {
        let db = Database::load_test_data().expect("Failed to load database");
        let set = afuris(&db);
        let mut inventory = Inventory::default();
        let filter = InventoryFilter {
            completion: Completion::Complete,
            ..Default::default()
        };

        assert!(!filter.matches(set, &inventory));

        for part in &set.parts {
            inventory.set_owned(&part.name, part.required);
        }
        assert!(filter.matches(set, &inventory));
    }

    #[test]
    fn market_url_uses_warframe_market_slugs() {
        assert_eq!(
            market_url("Titania Prime Set"),
            "https://warframe.market/items/titania_prime_set"
        );
        assert_eq!(
            market_url("Titania Prime Systems Blueprint"),
            "https://warframe.market/items/titania_prime_systems_blueprint"
        );
        assert_eq!(
            market_url("Akjagara Prime Receiver"),
            "https://warframe.market/items/akjagara_prime_receiver"
        );
    }
}
