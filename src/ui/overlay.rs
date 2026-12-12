use eframe::egui;
use log::debug;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::{database::Database, inventory::Ownership, ui::state::InventoryState};

pub(crate) const NEEDED_COLOR: egui::Color32 = egui::Color32::from_rgb(0, 200, 255);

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

pub fn draw_overlay(ui: &mut egui::Ui, state: &OverlayState) {
    if !state.rewards.is_empty() {
        ui.heading(egui::RichText::new("Rewards").color(egui::Color32::WHITE));
        draw_reward_list_with_style(ui, &state.rewards, RewardListStyle::Overlay, None);
    }
}

/// Draw rewards using the surrounding UI's normal text colors.
///
/// With an `inventory`, rewards that belong to a prime set get buttons to change the owned count.
pub fn draw_reward_list(ui: &mut egui::Ui, rewards: &[Reward], inventory: Option<&InventoryState>) {
    draw_reward_list_with_style(ui, rewards, RewardListStyle::MainWindow, inventory);
}

#[derive(Clone, Copy)]
enum RewardListStyle {
    Overlay,
    MainWindow,
}

fn draw_reward_list_with_style(
    ui: &mut egui::Ui,
    rewards: &[Reward],
    style: RewardListStyle,
    inventory: Option<&InventoryState>,
) {
    for (chunk_index, chunk) in rewards.chunks(4).enumerate() {
        ui.columns(4, |columns| {
            for (i, reward) in chunk.iter().enumerate() {
                columns[i].push_id(chunk_index * 4 + i, |ui| {
                    ui.vertical(|ui| {
                        draw_reward(ui, reward, style);
                        draw_ownership(ui, reward, style);
                        if let Some(inventory) = inventory {
                            draw_inventory_buttons(ui, reward, inventory);
                        }
                    });
                });
            }
        });
    }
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

fn draw_ownership(ui: &mut egui::Ui, reward: &Reward, style: RewardListStyle) {
    let Some(ownership) = &reward.ownership else {
        return;
    };
    let text = ownership_text(ownership);
    match style {
        RewardListStyle::Overlay => {
            let color = if ownership.is_needed() {
                NEEDED_COLOR
            } else {
                egui::Color32::LIGHT_GRAY
            };
            ui.label(egui::RichText::new(text).color(color).strong());
        }
        RewardListStyle::MainWindow if ownership.is_needed() => {
            ui.strong(text);
        }
        RewardListStyle::MainWindow => {
            ui.weak(text);
        }
    }
}

fn draw_inventory_buttons(ui: &mut egui::Ui, reward: &Reward, inventory: &InventoryState) {
    let Some(ownership) = &reward.ownership else {
        return;
    };
    ui.horizontal(|ui| {
        if ui
            .small_button("+1")
            .on_hover_text("Add one to the inventory")
            .clicked()
        {
            inventory.update(|inventory| inventory.adjust(&reward.item_name, 1));
        }
        if ui
            .add_enabled(ownership.owned > 0, egui::Button::new("−1").small())
            .on_hover_text("Remove one from the inventory")
            .clicked()
        {
            inventory.update(|inventory| inventory.adjust(&reward.item_name, -1));
        }
    });
}

fn draw_reward(ui: &mut egui::Ui, reward: &Reward, style: RewardListStyle) {
    let value = format!("{}p, {}d", reward.platinum, reward.ducats);

    match (style, reward.is_best) {
        (RewardListStyle::Overlay, true) => {
            ui.label(
                egui::RichText::new(&reward.name)
                    .color(egui::Color32::GREEN)
                    .strong(),
            );
            ui.label(
                egui::RichText::new(value)
                    .color(egui::Color32::GREEN)
                    .strong(),
            );
            ui.label(
                egui::RichText::new("BEST")
                    .color(egui::Color32::GOLD)
                    .strong(),
            );
            ui.label(egui::RichText::new(&reward.set_info).color(egui::Color32::LIGHT_GRAY));
        }
        (RewardListStyle::Overlay, false) => {
            ui.label(egui::RichText::new(&reward.name).color(egui::Color32::LIGHT_GRAY));
            ui.label(egui::RichText::new(value).color(egui::Color32::LIGHT_GRAY));
            ui.label(egui::RichText::new(&reward.set_info).color(egui::Color32::LIGHT_GRAY));
        }
        (RewardListStyle::MainWindow, true) => {
            ui.strong(&reward.name);
            ui.strong(value);
            ui.strong("BEST");
            ui.weak(&reward.set_info);
        }
        (RewardListStyle::MainWindow, false) => {
            ui.label(&reward.name);
            ui.label(value);
            ui.weak(&reward.set_info);
        }
    }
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
            },
            Reward {
                name: "Forma Blueprint".to_string(),
                item_name: "Forma Blueprint".to_string(),
                ownership: None,
                platinum: 11.0,
                ducats: 0,
                is_best: true,
                set_info: String::new(),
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
        }];
        state.last_update = Some(Instant::now() - Duration::from_secs(11));

        state.clear_if_timed_out(Duration::from_secs(10));

        assert!(state.rewards.is_empty());
        assert!(state.last_update.is_none());
    }
}
