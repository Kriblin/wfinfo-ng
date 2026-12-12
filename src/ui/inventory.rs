use std::sync::Arc;

use eframe::egui;

use crate::{
    database::{Database, PrimeSet},
    inventory::Inventory,
    models::item::EquipmentType,
    ui::state::InventoryState,
};

/// Window for tracking owned prime parts and mastered sets.
pub struct InventoryApp {
    database: Arc<Database>,
    inventory: InventoryState,
    filter: InventoryFilter,
}

#[derive(Clone, Debug, Default)]
struct InventoryFilter {
    search: String,
    item_type: Option<EquipmentType>,
    hide_mastered: bool,
    only_incomplete: bool,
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
        if self.only_incomplete {
            let (complete, total) = inventory.set_progress(set);
            if complete >= total {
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
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let snapshot = self.inventory.read(Inventory::clone);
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

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut any_shown = false;
                for item_type in EquipmentType::ALL {
                    let sets: Vec<&PrimeSet> = self
                        .database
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
                        .show(ui, |ui| {
                            for set in sets {
                                draw_set(ui, set, &snapshot, &mut changes);
                            }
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
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.filter.hide_mastered, "Hide mastered");
            ui.checkbox(&mut self.filter.only_incomplete, "Only incomplete");
            ui.checkbox(&mut self.filter.only_vaulted, "Only vaulted");
        });
    }
}

fn draw_set(ui: &mut egui::Ui, set: &PrimeSet, inventory: &Inventory, changes: &mut Vec<Change>) {
    let (complete, total) = inventory.set_progress(set);
    let ready = complete == total;
    let mut mastered = inventory.is_mastered(&set.name);
    let id = ui.make_persistent_id(("inventory-set", &set.name));

    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
        .show_header(ui, |ui| {
            if ui
                .checkbox(&mut mastered, "")
                .on_hover_text("Mastered")
                .changed()
            {
                changes.push(Change::Mastered(set.name.clone(), mastered));
            }
            let name = egui::RichText::new(&set.name);
            if mastered {
                ui.label(name.weak());
            } else if ready {
                ui.label(name.strong());
            } else {
                ui.label(name);
            }
            ui.weak(format!("{complete}/{total}"));
            if let Some(platinum) = set.platinum {
                ui.weak(format!("{platinum:.0}p"));
            }
            if set.vaulted {
                ui.weak("vaulted");
            }
            if ready && !mastered {
                ui.colored_label(egui::Color32::from_rgb(0, 200, 255), "Ready to build");
            }
        })
        .body(|ui| {
            egui::Grid::new(("inventory-parts", &set.name))
                .striped(true)
                .num_columns(5)
                .show(ui, |ui| {
                    ui.strong("Part");
                    ui.strong("Owned");
                    ui.strong("Plat");
                    ui.strong("Ducats");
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
                        ui.end_row();
                    }
                });
        });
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
            only_incomplete: true,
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
}
