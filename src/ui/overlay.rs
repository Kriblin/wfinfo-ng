use eframe::egui;
use log::debug;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::{
    database::Database,
    inventory::Ownership,
    ui::{
        auto_add::RewardScreen,
        state::InventoryState,
        theme::{
            self, Tone, palette,
            widgets::{self, CardStyle},
        },
    },
};

#[derive(Clone, Debug, PartialEq)]
pub struct Reward {
    /// Name as shown on the reward screen.
    pub name: String,
    /// Canonical item name, used for inventory lookups.
    pub item_name: String,
    /// Inventory status, if the item is part of a prime set.
    pub ownership: Option<Ownership>,
    pub platinum: f32,
    pub ducats: usize,
    pub is_best: bool,
    pub set_info: String,
    /// Position of the reward's card on the reward screen, from the left. Unrecognised cards are
    /// not rewards, so this can differ from the reward's index.
    pub slot: usize,
}

/// The rewards of a scanned reward screen, sent to the UI.
#[derive(Clone, Debug)]
pub struct RewardScan {
    pub rewards: Vec<Reward>,
    /// Where the screen was captured, to tell which card was clicked.
    pub screen: RewardScreen,
}

#[derive(Clone, Debug, Default)]
pub struct OverlayState {
    pub rewards: Vec<Reward>,
    pub last_update: Option<Instant>,
}

impl OverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_rewards(&mut self, rewards: Vec<Reward>) {
        self.rewards = rewards;
        self.last_update = Some(Instant::now());
    }

    pub fn try_receive(&mut self, receiver: &Receiver<Vec<Reward>>) -> bool {
        let mut did_update = false;
        while let Ok(rewards) = receiver.try_recv() {
            self.rewards = rewards;
            self.last_update = Some(Instant::now());
            did_update = true;
        }
        did_update
    }

    pub fn clear_if_timed_out(&mut self, timeout: Duration) {
        if let Some(last_update) = self.last_update {
            let elapsed = last_update.elapsed();
            if elapsed > timeout {
                debug!(
                    "Overlay timed out: elapsed={:?} > timeout={:?}, clearing rewards_count={}",
                    elapsed,
                    timeout,
                    self.rewards.len()
                );
                self.rewards.clear();
                self.last_update = None;
            }
        }
    }

    pub fn is_visible(&self) -> bool {
        !self.rewards.is_empty()
    }
}

/// Recomputes the inventory status of each reward.
pub fn refresh_ownership(rewards: &mut [Reward], database: &Database, inventory: &InventoryState) {
    inventory.read(|inventory| {
        for reward in rewards {
            reward.ownership = inventory.ownership(database, &reward.item_name);
        }
    });
}

/// Width of one reward card, in points.
pub const REWARD_CARD_WIDTH: f32 = 200.0;

/// The reward cards drawn over the game.
pub fn draw_overlay(ui: &mut egui::Ui, state: &OverlayState) {
    if state.rewards.is_empty() {
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (index, reward) in state.rewards.iter().enumerate() {
            ui.push_id(index, |ui| {
                reward_card(ui, reward, RewardListStyle::Overlay, None)
            });
        }
    });
}

/// Size of the overlay window for `count` reward cards.
pub fn overlay_size(count: usize) -> egui::Vec2 {
    egui::vec2(
        count.max(1) as f32 * (REWARD_CARD_WIDTH + 8.0) + 16.0,
        240.0,
    )
}

/// Draw rewards as cards in the main window, as many per row as fit.
///
/// With an `inventory`, rewards that belong to a prime set get buttons to change the owned count.
pub fn draw_reward_list(ui: &mut egui::Ui, rewards: &[Reward], inventory: Option<&InventoryState>) {
    let spacing = 8.0;
    let columns = ((ui.available_width() + spacing) / (REWARD_CARD_WIDTH + spacing))
        .floor()
        .clamp(1.0, 4.0) as usize;
    for (row_index, row) in rewards.chunks(columns).enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = spacing;
            for (index, reward) in row.iter().enumerate() {
                ui.push_id(row_index * columns + index, |ui| {
                    reward_card(ui, reward, RewardListStyle::MainWindow, inventory)
                });
            }
        });
        ui.add_space(spacing);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RewardListStyle {
    Overlay,
    MainWindow,
}

pub(crate) fn ownership_text(ownership: &Ownership) -> String {
    let mut text = format!("Owned {}/{}", ownership.owned, ownership.required);
    if ownership.set_mastered {
        text.push_str(" · Mastered");
    } else if ownership.is_needed() {
        text.push_str(" · NEEDED");
    }
    text
}

/// One reward: value first, then the name, then what the inventory says about it.
fn reward_card(
    ui: &mut egui::Ui,
    reward: &Reward,
    style: RewardListStyle,
    inventory: Option<&InventoryState>,
) {
    let mut card = if reward.is_best {
        CardStyle::highlighted(palette::GOLD)
    } else {
        CardStyle::default()
    };
    if style == RewardListStyle::Overlay {
        card = card.fill(palette::OVERLAY_FILL);
    }
    let inner_width = REWARD_CARD_WIDTH - 2.0 * card.margin;

    widgets::chamfer_card(ui, card, |ui| {
        ui.set_width(inner_width);
        ui.spacing_mut().item_spacing.y = 4.0;

        ui.horizontal(|ui| {
            let color = if reward.is_best {
                palette::GOLD
            } else {
                palette::TEXT
            };
            widgets::platinum(ui, reward.platinum, 26.0, color);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::ducats(ui, reward.ducats, 14.0, palette::TEXT);
            });
        });

        ui.add(
            egui::Label::new(
                egui::RichText::new(&reward.name)
                    .font(theme::body(14.0))
                    .color(palette::TEXT),
            )
            .wrap(),
        );

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if reward.is_best {
                widgets::tag(ui, "Pick", Tone::Value);
            }
            if let Some(ownership) = &reward.ownership {
                if ownership.set_mastered {
                    widgets::tag(ui, "Mastered", Tone::Neutral);
                } else if ownership.is_needed() {
                    widgets::tag(ui, "Needed", Tone::Needed);
                }
                ui.label(
                    egui::RichText::new(format!(
                        "owned {}/{}",
                        ownership.owned, ownership.required
                    ))
                    .font(theme::mono(12.0))
                    .color(palette::MUTED),
                );
            }
        });

        if !reward.set_info.is_empty() {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&reward.set_info)
                        .font(theme::body(12.0))
                        .color(palette::MUTED),
                )
                .truncate(),
            );
        }

        if let Some(inventory) = inventory {
            draw_inventory_buttons(ui, reward, inventory);
        }
    });
}

fn draw_inventory_buttons(ui: &mut egui::Ui, reward: &Reward, inventory: &InventoryState) {
    let Some(ownership) = &reward.ownership else {
        return;
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if ui
            .add_enabled(ownership.owned > 0, egui::Button::new("−").small())
            .on_hover_text("Remove one from the inventory")
            .clicked()
        {
            inventory.update(|inventory| inventory.adjust(&reward.item_name, -1));
        }
        if ui
            .add(egui::Button::new("+").small())
            .on_hover_text("Add one to the inventory")
            .clicked()
        {
            inventory.update(|inventory| inventory.adjust(&reward.item_name, 1));
        }
        ui.label(
            egui::RichText::new("inventory")
                .font(theme::body(12.0))
                .color(palette::MUTED),
        );
    });
}

pub struct OverlayApp {
    state: OverlayState,
    receiver: Receiver<Vec<Reward>>,
}

impl OverlayApp {
    pub fn new(receiver: Receiver<Vec<Reward>>) -> Self {
        Self {
            state: OverlayState::new(),
            receiver,
        }
    }
}

impl eframe::App for OverlayApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let did_update = self.state.try_receive(&self.receiver);

        if did_update {
            ctx.request_repaint();
            debug!(
                "Overlay received update: rewards_count={}, rewards={:?}, last_update_elapsed={:?}",
                self.state.rewards.len(),
                self.state.rewards,
                self.state.last_update.map(|t| t.elapsed()),
            );
        }

        if self.state.is_visible()
            && let Some(last_update) = self.state.last_update
        {
            let timeout = Duration::from_secs(10);
            if last_update.elapsed() >= timeout {
                self.state.rewards.clear();
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(timeout - last_update.elapsed());
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        draw_overlay(ui, &self.state);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_set_rewards() {
        let mut state = OverlayState::new();
        let rewards = vec![Reward {
            name: "Test Item".to_string(),
            item_name: "Test Item".to_string(),
            ownership: None,
            platinum: 10.0,
            ducats: 15,
            is_best: true,
            set_info: "".to_string(),
            slot: 0,
        }];
        state.set_rewards(rewards.clone());
        assert_eq!(state.rewards, rewards);
    }

    #[test]
    fn test_receiver_updates_rewards() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut state = OverlayState::new();
        let rewards = vec![Reward {
            name: "Test Item".to_string(),
            item_name: "Test Item".to_string(),
            ownership: None,
            platinum: 10.0,
            ducats: 15,
            is_best: true,
            set_info: "".to_string(),
            slot: 0,
        }];
        tx.send(rewards.clone()).unwrap();

        state.try_receive(&rx);
        assert_eq!(state.rewards, rewards);
    }

    #[test]
    fn ownership_text_marks_needed_and_mastered() {
        let mut ownership = Ownership {
            owned: 1,
            required: 2,
            set_mastered: false,
        };
        assert_eq!(ownership_text(&ownership), "Owned 1/2 · NEEDED");

        ownership.owned = 2;
        assert_eq!(ownership_text(&ownership), "Owned 2/2");

        ownership.set_mastered = true;
        assert_eq!(ownership_text(&ownership), "Owned 2/2 · Mastered");
    }

    #[test]
    fn refresh_ownership_uses_inventory() {
        use crate::inventory::Inventory;

        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = InventoryState::in_memory(Inventory::default());
        inventory.update(|inventory| inventory.adjust("Afuris Prime Barrel", 1));

        let mut rewards = vec![
            Reward {
                name: "Afuris Prime Barrel".to_string(),
                item_name: "Afuris Prime Barrel".to_string(),
                ownership: None,
                platinum: 5.0,
                ducats: 15,
                is_best: false,
                set_info: String::new(),
                slot: 0,
            },
            Reward {
                name: "Forma Blueprint".to_string(),
                item_name: "Forma Blueprint".to_string(),
                ownership: None,
                platinum: 11.0,
                ducats: 0,
                is_best: true,
                set_info: String::new(),
                slot: 0,
            },
        ];
        refresh_ownership(&mut rewards, &db, &inventory);

        assert_eq!(
            rewards[0].ownership,
            Some(Ownership {
                owned: 1,
                required: 2,
                set_mastered: false
            })
        );
        assert_eq!(rewards[1].ownership, None);
    }

    #[test]
    fn test_timeout_clears_rewards() {
        let mut state = OverlayState::new();
        state.rewards = vec![Reward {
            name: "Test Item".to_string(),
            item_name: "Test Item".to_string(),
            ownership: None,
            platinum: 10.0,
            ducats: 15,
            is_best: true,
            set_info: "".to_string(),
            slot: 0,
        }];
        state.last_update = Some(Instant::now() - Duration::from_secs(11));

        state.clear_if_timed_out(Duration::from_secs(10));

        assert!(state.rewards.is_empty());
        assert!(state.last_update.is_none());
    }
}
