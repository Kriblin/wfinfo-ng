//! Auto add, a port of WFinfo's "Auto Add": every relic reward screen of a mission is queued
//! with the reward the player picked, so it can be added to the inventory after the mission.
//!
//! The pick is the card the player clicked while the screen was open. Without a click it is the
//! card marked as the best pick. The queue is kept in memory only, as in WFinfo.

use std::{
    sync::{
        Arc, Mutex, Once, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use eframe::egui;

use crate::{
    capture::source::CaptureOrigin,
    database::Database,
    inventory::Inventory,
    ocr::reward_slot_at,
    ui::{
        overlay::{Reward, ownership_text},
        state::{InventoryState, SCREEN_TIMEOUT},
        theme::{
            self, Tone, palette,
            widgets::{self, CardStyle},
        },
    },
};

/// Where a captured reward screen is, to tell which card a click was on.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RewardScreen {
    /// Position of the capture on the screen.
    pub origin: CaptureOrigin,
    /// Size of the capture, in pixels.
    pub width: u32,
    pub height: u32,
    /// Number of cards on the screen (3 or 4), recognised or not.
    pub slot_count: usize,
    /// The in-game UI scale the cards are drawn at.
    pub ui_scaling: f32,
}

impl RewardScreen {
    /// The card at the screen position `(x, y)`, in the same pixels as [`CaptureOrigin`].
    pub fn slot_at(&self, x: f64, y: f64) -> Option<usize> {
        reward_slot_at(
            self.width,
            self.height,
            self.slot_count,
            self.ui_scaling,
            (
                (x - f64::from(self.origin.x)) as f32,
                (y - f64::from(self.origin.y)) as f32,
            ),
        )
    }
}

/// Why a reward is the selected one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// Nothing was clicked: the card marked as the best pick.
    Pick,
    /// The player clicked the card on the reward screen.
    Clicked,
    /// The player chose it in the auto add window.
    Chosen,
}

/// One reward screen and the reward picked on it.
#[derive(Clone, Debug)]
pub struct AutoAddEntry {
    pub rewards: Vec<Reward>,
    /// Index into `rewards`.
    pub selected: usize,
    pub selection: Selection,
    screen: RewardScreen,
    /// Clicks may still change the selection. Cleared when the game log says the screen closed.
    open: bool,
    recorded_at: Instant,
}

impl AutoAddEntry {
    pub fn selected_reward(&self) -> Option<&Reward> {
        self.rewards.get(self.selected)
    }

    /// Whether the reward screen is still open. A screen without a close line in the log (for
    /// example a manual scan without the game log) counts as closed after [`SCREEN_TIMEOUT`].
    fn is_open(&self, now: Instant) -> bool {
        self.open && now.saturating_duration_since(self.recorded_at) < SCREEN_TIMEOUT
    }

    fn same_rewards(&self, rewards: &[Reward]) -> bool {
        self.rewards.len() == rewards.len()
            && self
                .rewards
                .iter()
                .zip(rewards)
                .all(|(a, b)| a.item_name == b.item_name && a.slot == b.slot)
    }
}

/// Whether clicks on the reward screen can be seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClickTracking {
    /// The listener has not started (auto add was never on).
    Off,
    Active,
    /// The listener failed, for example on native Wayland. Selections stay on the best pick.
    Unavailable(String),
}

#[derive(Debug)]
struct Inner {
    entries: Vec<AutoAddEntry>,
    click_tracking: ClickTracking,
    /// The mission ended with entries in the queue: the window should open.
    pending_show: bool,
}

/// The auto add queue, shared by the log watcher, the click listener, the scan thread and the UI.
#[derive(Clone)]
pub struct AutoAddState {
    enabled: Arc<AtomicBool>,
    inner: Arc<Mutex<Inner>>,
    repaint: Arc<OnceLock<egui::Context>>,
    /// Starts the click listener, once, the first time auto add is enabled.
    click_watcher: fn(AutoAddState),
    click_watcher_started: Arc<Once>,
}

impl AutoAddState {
    /// `click_watcher` starts listening for clicks and reports them with [`Self::click`]. It is
    /// called once, when auto add is first enabled.
    pub fn new(enabled: bool, click_watcher: fn(AutoAddState)) -> Self {
        let state = Self {
            enabled: Arc::new(AtomicBool::new(false)),
            inner: Arc::new(Mutex::new(Inner {
                entries: Vec::new(),
                click_tracking: ClickTracking::Off,
                pending_show: false,
            })),
            repaint: Arc::new(OnceLock::new()),
            click_watcher,
            click_watcher_started: Arc::new(Once::new()),
        };
        state.set_enabled(enabled);
        state
    }

    /// Repaints `ctx` on every change.
    pub fn attach(&self, ctx: egui::Context) {
        let _ = self.repaint.set(ctx);
    }

    fn read<R>(&self, f: impl FnOnce(&Inner) -> R) -> R {
        f(&self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn change<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let result = f(&mut self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner));
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
        result
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Turns auto add on or off. While it is off, nothing is queued; the queue is kept.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if enabled {
            let state = self.clone();
            self.click_watcher_started
                .call_once(|| (self.click_watcher)(state));
        }
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
    }

    pub fn set_click_tracking(&self, tracking: ClickTracking) {
        self.change(|inner| inner.click_tracking = tracking);
    }

    pub fn click_tracking(&self) -> ClickTracking {
        self.read(|inner| inner.click_tracking.clone())
    }

    pub fn len(&self) -> usize {
        self.read(|inner| inner.entries.len())
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn entries(&self) -> Vec<AutoAddEntry> {
        self.read(|inner| inner.entries.clone())
    }

    /// Queues the rewards of a scanned reward screen.
    ///
    /// A scan of a screen that is still open with the same rewards (a retry or a second scan)
    /// updates the queued entry and keeps its selection, like WFinfo, which records a screen only
    /// if it differs from the last one.
    pub fn record(&self, rewards: Vec<Reward>, screen: RewardScreen, now: Instant) {
        if !self.is_enabled() || rewards.is_empty() {
            return;
        }
        self.change(|inner| {
            if let Some(last) = inner.entries.last_mut()
                && last.is_open(now)
                && last.same_rewards(&rewards)
            {
                last.screen = screen;
                last.rewards = rewards;
                return;
            }
            for entry in &mut inner.entries {
                entry.open = false;
            }
            let selected = rewards
                .iter()
                .position(|reward| reward.is_best)
                .unwrap_or(0);
            inner.entries.push(AutoAddEntry {
                rewards,
                selected,
                selection: Selection::Pick,
                screen,
                open: true,
                recorded_at: now,
            });
        });
    }

    /// A left click at the screen position `(x, y)`. On a card of the open reward screen, it
    /// selects that card's reward; the last click wins.
    pub fn click(&self, x: f64, y: f64, now: Instant) {
        if !self.is_enabled() {
            return;
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(entry) = inner.entries.last_mut().filter(|entry| entry.is_open(now)) else {
            return;
        };
        let Some(slot) = entry.screen.slot_at(x, y) else {
            return;
        };
        let Some(index) = entry.rewards.iter().position(|reward| reward.slot == slot) else {
            return;
        };
        entry.selected = index;
        entry.selection = Selection::Clicked;
        drop(inner);
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
    }

    /// The game log says the reward screen closed: clicks no longer change the selection.
    pub fn screen_closed(&self) {
        self.change(|inner| {
            if let Some(last) = inner.entries.last_mut() {
                last.open = false;
            }
        });
    }

    /// The game log says the mission ended: the window opens if anything is queued.
    pub fn mission_ended(&self) {
        let enabled = self.is_enabled();
        self.change(|inner| {
            for entry in &mut inner.entries {
                entry.open = false;
            }
            if enabled && !inner.entries.is_empty() {
                inner.pending_show = true;
            }
        });
    }

    /// Whether the window should open, once per mission end.
    pub fn take_pending_show(&self) -> bool {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut inner.pending_show)
    }

    /// Selects reward `option` of entry `index`.
    pub fn select(&self, index: usize, option: usize) {
        self.change(|inner| {
            if let Some(entry) = inner.entries.get_mut(index)
                && option < entry.rewards.len()
            {
                entry.selected = option;
                entry.selection = Selection::Chosen;
            }
        });
    }

    /// Adds the selected reward of entry `index` to the inventory and removes the entry.
    ///
    /// Only prime parts are counted; any other reward (such as Forma) is just removed.
    pub fn save(&self, index: usize, inventory: &InventoryState, database: &Database) {
        let Some(entry) =
            self.change(|inner| (index < inner.entries.len()).then(|| inner.entries.remove(index)))
        else {
            return;
        };
        inventory.update(|inventory| add_selected(inventory, &entry, database));
    }

    /// Saves every entry, writing the inventory once.
    pub fn save_all(&self, inventory: &InventoryState, database: &Database) {
        let entries = self.change(|inner| std::mem::take(&mut inner.entries));
        inventory.update(|inventory| {
            for entry in &entries {
                add_selected(inventory, entry, database);
            }
        });
    }

    /// Removes entry `index` without changing the inventory.
    pub fn dismiss(&self, index: usize) {
        self.change(|inner| {
            if index < inner.entries.len() {
                inner.entries.remove(index);
            }
        });
    }

    pub fn dismiss_all(&self) {
        self.change(|inner| inner.entries.clear());
    }
}

fn add_selected(inventory: &mut Inventory, entry: &AutoAddEntry, database: &Database) {
    if let Some(reward) = entry.selected_reward()
        && database.set_for_part(&reward.item_name).is_some()
    {
        inventory.adjust(&reward.item_name, 1);
    }
}

/// The auto add window: the queued reward screens, each with the reward to add.
pub struct AutoAddApp {
    state: AutoAddState,
    inventory: InventoryState,
    database: Arc<Database>,
}

impl AutoAddApp {
    pub fn new(state: AutoAddState, inventory: InventoryState, database: Arc<Database>) -> Self {
        Self {
            state,
            inventory,
            database,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let entries = self.state.entries();

        egui::Panel::bottom("auto-add-footer")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| self.draw_footer(ui, entries.len()));

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.inner_margin(16))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("AUTO ADD")
                        .font(theme::display(20.0))
                        .extra_letter_spacing(1.5),
                );
                ui.label(
                    egui::RichText::new(
                        "The reward you picked on each relic. Save adds it to the inventory.",
                    )
                    .color(palette::MUTED),
                );
                ui.add_space(8.0);
                self.draw_banners(ui);

                if entries.is_empty() {
                    widgets::empty_state(
                        ui,
                        "Nothing to add",
                        "While auto add is on, the rewards of each relic are listed here.",
                        &[],
                    );
                    return;
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (index, entry) in entries.iter().enumerate() {
                            ui.push_id(index, |ui| self.draw_entry(ui, index, entry));
                            ui.add_space(6.0);
                        }
                    });
            });
    }

    fn draw_banners(&self, ui: &mut egui::Ui) {
        if !self.state.is_enabled() {
            widgets::banner(
                ui,
                Tone::Neutral,
                "Auto add is off: new rewards are not listed. Turn it on in the main window.",
            );
            ui.add_space(6.0);
        }
        if let ClickTracking::Unavailable(reason) = self.state.click_tracking() {
            widgets::banner(
                ui,
                Tone::Working,
                &format!(
                    "Clicks on the reward screen cannot be seen ({reason}), so the best pick is \
                     selected. Check the selection before saving."
                ),
            );
            ui.add_space(6.0);
        }
    }

    fn draw_entry(&self, ui: &mut egui::Ui, index: usize, entry: &AutoAddEntry) {
        widgets::chamfer_card(ui, CardStyle::default(), |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let selected_name = entry
                    .selected_reward()
                    .map_or("", |reward| reward.name.as_str());
                egui::ComboBox::from_id_salt("reward")
                    .selected_text(selected_name)
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        for (option, reward) in entry.rewards.iter().enumerate() {
                            let text = format!(
                                "{}  ·  {}p  ·  {}d",
                                reward.name,
                                widgets::platinum_text(reward.platinum),
                                reward.ducats
                            );
                            if ui
                                .selectable_label(option == entry.selected, text)
                                .clicked()
                            {
                                self.state.select(index, option);
                            }
                        }
                    });
                match entry.selection {
                    Selection::Clicked => {
                        widgets::tag(ui, "Clicked", Tone::Value)
                            .on_hover_text("You clicked this reward on the reward screen");
                    }
                    Selection::Pick => {
                        widgets::tag(ui, "Best pick", Tone::Neutral)
                            .on_hover_text("No click was seen, so the best pick is selected");
                    }
                    Selection::Chosen => {}
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(widgets::quiet_button("✕"))
                        .on_hover_text("Dismiss without changing the inventory")
                        .clicked()
                    {
                        self.state.dismiss(index);
                    }
                    if ui
                        .add(widgets::primary_button("✓ Save"))
                        .on_hover_text("Add one to the inventory")
                        .clicked()
                    {
                        self.state.save(index, &self.inventory, &self.database);
                    }
                });
            });

            let detail = entry.selected_reward().map(|reward| {
                self.inventory
                    .read(|inventory| inventory.ownership(&self.database, &reward.item_name))
                    .map_or_else(
                        || "Not a prime part: Save only removes it.".to_string(),
                        |ownership| ownership_text(&ownership),
                    )
            });
            if let Some(detail) = detail {
                ui.label(
                    egui::RichText::new(detail)
                        .font(theme::mono(12.0))
                        .color(palette::MUTED),
                );
            }
        });
    }

    fn draw_footer(&self, ui: &mut egui::Ui, count: usize) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(match count {
                    0 => "Nothing queued".to_string(),
                    1 => "1 relic".to_string(),
                    n => format!("{n} relics"),
                })
                .color(palette::MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(count > 0, widgets::primary_button("Save all"))
                    .clicked()
                {
                    self.state.save_all(&self.inventory, &self.database);
                }
                if ui
                    .add_enabled(count > 0, widgets::quiet_button("Dismiss all"))
                    .clicked()
                {
                    self.state.dismiss_all();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn no_watcher(_: AutoAddState) {}

    fn reward(name: &str, slot: usize, is_best: bool) -> Reward {
        Reward {
            name: name.to_string(),
            item_name: name.to_string(),
            ownership: None,
            platinum: 0.0,
            ducats: 0,
            is_best,
            set_info: String::new(),
            slot,
        }
    }

    /// A 1080p capture of a 4-card screen at the origin. Card `n` is centred at x = 597 + 242n.
    fn screen() -> RewardScreen {
        RewardScreen {
            origin: CaptureOrigin::default(),
            width: 1920,
            height: 1080,
            slot_count: 4,
            ui_scaling: 1.0,
        }
    }

    fn card_x(slot: usize) -> f64 {
        597.0 + 242.0 * slot as f64
    }

    /// Four cards; the third is unrecognised, so the last reward is in slot 3.
    fn rewards() -> Vec<Reward> {
        vec![
            reward("Afuris Prime Barrel", 0, false),
            reward("Forma Blueprint", 1, true),
            reward("Afuris Prime Link", 3, false),
        ]
    }

    #[test]
    fn records_with_the_best_pick_selected() {
        let state = AutoAddState::new(true, no_watcher);
        state.record(rewards(), screen(), Instant::now());

        let entries = state.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].selected, 1);
        assert_eq!(entries[0].selection, Selection::Pick);
    }

    #[test]
    fn records_nothing_while_disabled() {
        let state = AutoAddState::new(false, no_watcher);
        state.record(rewards(), screen(), Instant::now());
        assert!(state.is_empty());

        state.set_enabled(true);
        state.record(Vec::new(), screen(), Instant::now());
        assert!(state.is_empty());
    }

    #[test]
    fn same_open_screen_is_recorded_once() {
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();
        state.record(rewards(), screen(), now);
        state.click(card_x(0), 300.0, now);
        state.record(rewards(), screen(), now + Duration::from_secs(2));
        assert_eq!(state.len(), 1);
        assert_eq!(state.entries()[0].selection, Selection::Clicked);

        // The same rewards on the next relic are a new entry.
        state.screen_closed();
        state.record(rewards(), screen(), now + Duration::from_secs(40));
        assert_eq!(state.len(), 2);
    }

    #[test]
    fn click_on_a_card_selects_its_reward() {
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();
        state.record(rewards(), screen(), now);

        state.click(card_x(3), 300.0, now);
        let entry = &state.entries()[0];
        assert_eq!(entry.selected, 2);
        assert_eq!(entry.selection, Selection::Clicked);

        // The last click wins.
        state.click(card_x(0), 300.0, now);
        assert_eq!(state.entries()[0].selected, 0);
    }

    #[test]
    fn clicks_off_the_cards_or_after_close_are_ignored() {
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();
        state.record(rewards(), screen(), now);

        // Beside and above the cards, and on the unrecognised card.
        state.click(100.0, 300.0, now);
        state.click(card_x(0), 100.0, now);
        state.click(card_x(2), 300.0, now);
        assert_eq!(state.entries()[0].selection, Selection::Pick);

        state.screen_closed();
        state.click(card_x(0), 300.0, now);
        assert_eq!(state.entries()[0].selection, Selection::Pick);

        // Without a close line, the screen times out.
        let state = AutoAddState::new(true, no_watcher);
        state.record(rewards(), screen(), now);
        state.click(card_x(0), 300.0, now + SCREEN_TIMEOUT);
        assert_eq!(state.entries()[0].selection, Selection::Pick);
    }

    #[test]
    fn clicks_are_relative_to_the_capture() {
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();
        let screen = RewardScreen {
            origin: CaptureOrigin {
                x: 1920,
                y: 100,
                scale: 1.0,
            },
            ..screen()
        };
        state.record(rewards(), screen, now);
        state.click(1920.0 + card_x(0), 400.0, now);
        assert_eq!(state.entries()[0].selected, 0);
    }

    #[test]
    fn mission_end_shows_the_window_once() {
        let state = AutoAddState::new(true, no_watcher);
        state.mission_ended();
        assert!(!state.take_pending_show());

        state.record(rewards(), screen(), Instant::now());
        state.mission_ended();
        assert!(state.take_pending_show());
        assert!(!state.take_pending_show());
    }

    #[test]
    fn save_counts_prime_parts_only() {
        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = InventoryState::in_memory(Inventory::default());
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();

        // Forma is the best pick: saving it only removes the entry.
        state.record(rewards(), screen(), now);
        state.save(0, &inventory, &db);
        assert!(state.is_empty());
        assert_eq!(inventory.revision(), 0);

        state.record(rewards(), screen(), now + Duration::from_secs(60));
        state.select(0, 2);
        assert_eq!(state.entries()[0].selection, Selection::Chosen);
        state.save(0, &inventory, &db);
        assert_eq!(
            inventory.read(|inventory| inventory.owned("Afuris Prime Link")),
            1
        );
    }

    #[test]
    fn save_all_writes_the_inventory_once() {
        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = InventoryState::in_memory(Inventory::default());
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();

        state.record(rewards(), screen(), now);
        state.click(card_x(0), 300.0, now);
        state.screen_closed();
        state.record(rewards(), screen(), now + Duration::from_secs(60));
        state.click(card_x(0), 300.0, now + Duration::from_secs(60));

        state.save_all(&inventory, &db);
        assert!(state.is_empty());
        assert_eq!(
            inventory.read(|inventory| inventory.owned("Afuris Prime Barrel")),
            2
        );
        assert_eq!(inventory.revision(), 1);
    }

    #[test]
    fn dismiss_leaves_the_inventory_alone() {
        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = InventoryState::in_memory(Inventory::default());
        let state = AutoAddState::new(true, no_watcher);
        let now = Instant::now();
        state.record(rewards(), screen(), now);
        state.screen_closed();
        state.record(rewards(), screen(), now + Duration::from_secs(60));

        state.dismiss(0);
        assert_eq!(state.len(), 1);
        state.dismiss_all();
        assert!(state.is_empty());
        state.save_all(&inventory, &db);
        assert_eq!(inventory.revision(), 0);
    }

    #[test]
    fn click_watcher_starts_once_when_enabled() {
        static STARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn count(_: AutoAddState) {
            STARTS.fetch_add(1, Ordering::SeqCst);
        }

        let state = AutoAddState::new(false, count);
        assert_eq!(STARTS.load(Ordering::SeqCst), 0);
        state.set_enabled(true);
        state.set_enabled(false);
        state.set_enabled(true);
        assert_eq!(STARTS.load(Ordering::SeqCst), 1);
    }
}
