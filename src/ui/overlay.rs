use eframe::egui;
use std::time::{Duration, Instant};

use crate::{
    capture::monitors::XMonitor,
    database::Database,
    inventory::Ownership,
    ui::{
        snapit::{TileLabel, draw_tile_labels},
        state::{InventoryState, StatusView},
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
    /// When the scan found them; the reward overlay times out from here.
    pub at: Instant,
}

/// How long the reward cards stay over the game after a scan.
pub const REWARD_OVERLAY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct OverlayState {
    pub rewards: Vec<Reward>,
    pub last_update: Option<Instant>,
}

impl OverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `rewards`, found by a scan at `at`.
    pub fn set_rewards(&mut self, rewards: Vec<Reward>, at: Instant) {
        self.rewards = rewards;
        self.last_update = Some(at);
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
pub fn draw_overlay(ui: &mut egui::Ui, rewards: &[Reward]) {
    if rewards.is_empty() {
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (index, reward) in rewards.iter().enumerate() {
            ui.push_id(index, |ui| {
                reward_card(ui, reward, RewardListStyle::Overlay, None);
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

/// Size of the status pill over the game.
pub const STATUS_PILL_SIZE: egui::Vec2 = egui::vec2(400.0, 44.0);

/// Top-left corner of the reward cards over the game.
pub const REWARD_OVERLAY_POSITION: egui::Pos2 = egui::pos2(0.0, 0.0);

/// Margin around the reward cards, inside the overlay.
const REWARD_OVERLAY_MARGIN: i8 = 8;

/// Where the status pill goes: centred at the top, but right of the widest reward overlay so it
/// never covers a card, and inside the monitor.
pub fn status_pill_position(monitor: egui::Vec2) -> egui::Pos2 {
    let centred = (monitor.x - STATUS_PILL_SIZE.x) / 2.0;
    let clear_of_rewards = REWARD_OVERLAY_POSITION.x + overlay_size(4).x + 16.0;
    let last_on_screen = (monitor.x - STATUS_PILL_SIZE.x - 16.0).max(0.0);
    egui::pos2(centred.max(clear_of_rewards).min(last_on_screen), 16.0)
}

/// Draws the reward cards with their margin, as the reward overlay shows them.
pub fn draw_reward_overlay(ui: &mut egui::Ui, rewards: &[Reward]) {
    egui::Frame::NONE
        .inner_margin(REWARD_OVERLAY_MARGIN)
        .show(ui, |ui| draw_overlay(ui, rewards));
}

/// Everything drawn over the game at one time, for a backend that draws all overlays on one
/// fullscreen surface (see [`OverlaySink`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayScene {
    /// The status pill, when it shows in game.
    pub status: Option<StatusView>,
    /// The reward cards; empty when none are shown.
    pub rewards: Vec<Reward>,
    /// The Snap-it tile labels.
    pub snapit: Option<SnapLabels>,
    /// The monitor the game is on, where the overlays go. `None` if it is not known.
    pub monitor: Option<XMonitor>,
}

/// Snap-it tile labels at their place on the screen.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapLabels {
    /// The labels, positioned in X pixels (the coordinates of [`XMonitor`]).
    pub labels: Vec<TileLabel>,
    /// X pixels per point of the capture, to place the labels when the monitor is not known.
    pub scale: f32,
}

impl OverlayScene {
    /// Whether nothing is shown.
    #[cfg_attr(
        all(
            not(test),
            not(all(
                unix,
                not(any(target_os = "macos", target_os = "ios", target_os = "android"))
            ))
        ),
        expect(
            dead_code,
            reason = "only the Wayland layer-shell overlay and the tests use it"
        )
    )]
    pub fn is_empty(&self) -> bool {
        self.status.is_none() && self.rewards.is_empty() && self.snapit.is_none()
    }
}

/// What the main window decides about the overlays, for an [`OverlaySink`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayUi {
    /// Whether the overlays are on.
    pub enabled: bool,
    /// The Snap-it tile labels, while they are shown.
    pub snapit: Option<SnapLabels>,
    /// The monitor the game is on. `None` if it is not known.
    pub monitor: Option<XMonitor>,
}

/// The rewards of one scan, for an [`OverlaySink`].
#[derive(Clone, Debug, PartialEq)]
pub struct ShownRewards {
    pub rewards: Vec<Reward>,
    /// When the scan found them. Rewards of an older scan never replace these.
    pub at: Instant,
}

/// Draws the overlays somewhere other than in egui viewports, such as on a Wayland layer
/// surface, without waiting for the main window's frames: a hidden main window gets them late.
///
/// The sink follows the scan status by itself. The scan thread sends it the rewards the moment
/// it finds them, and the main window sends the rest.
pub trait OverlaySink: Send + Sync {
    /// Uses `ui` from now on.
    fn set_ui(&self, ui: OverlayUi);
    /// Shows `rewards` until [`REWARD_OVERLAY_TIMEOUT`] after their scan, unless they are older
    /// than the rewards shown now.
    fn show_rewards(&self, rewards: ShownRewards);
    /// Whether the sink still draws. Once it stops, it does not start again.
    fn is_alive(&self) -> bool;
}

/// What the overlays show at `now`, and how long until that changes by itself (such as the
/// countdown moving or the rewards timing out). `status` is the scan status at `now`.
#[cfg_attr(
    all(
        not(test),
        not(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))
    ),
    expect(
        dead_code,
        reason = "only the Wayland layer-shell overlay and the tests use it"
    )
)]
pub fn compose_scene(
    ui: &OverlayUi,
    rewards: Option<&ShownRewards>,
    status: StatusView,
    now: Instant,
) -> (OverlayScene, Option<Duration>) {
    if !ui.enabled {
        return (OverlayScene::default(), None);
    }
    let mut next = status.next_change;
    let status = status.shows_in_game().then_some(status);
    let rewards = rewards
        .and_then(|shown| {
            let remaining =
                REWARD_OVERLAY_TIMEOUT.checked_sub(now.saturating_duration_since(shown.at))?;
            (!remaining.is_zero() && !shown.rewards.is_empty()).then_some((shown, remaining))
        })
        .map_or_else(Vec::new, |(shown, remaining)| {
            next = Some(next.map_or(remaining, |next| next.min(remaining)));
            shown.rewards.clone()
        });
    let scene = OverlayScene {
        status,
        rewards,
        snapit: ui.snapit.clone(),
        monitor: ui.monitor.clone(),
    };
    (scene, next)
}

/// Where a point in X pixels is on a surface of size `screen` (in points) that covers
/// `monitor`. Without a monitor, the surface is taken to start at the X origin, at `scale` X
/// pixels per point.
fn to_surface(
    point: egui::Pos2,
    monitor: Option<&XMonitor>,
    screen: egui::Vec2,
    scale: f32,
) -> egui::Pos2 {
    match monitor.filter(|monitor| monitor.width > 0 && monitor.height > 0) {
        Some(monitor) => egui::pos2(
            (point.x - monitor.x as f32) * screen.x / monitor.width as f32,
            (point.y - monitor.y as f32) * screen.y / monitor.height as f32,
        ),
        None => (point.to_vec2() / scale.max(0.1)).to_pos2(),
    }
}

/// Draws `scene` on a surface that covers a whole monitor of size `screen`, in points.
/// `monitor` is the game's monitor when the surface is on it, and `None` when the surface is on
/// some other output (such as when the game's monitor is not known).
///
/// The areas do not fade in: the surface is drawn only when the scene changes or egui asks, so a
/// fade would only add frames.
#[cfg_attr(
    not(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    )),
    expect(dead_code, reason = "only the Wayland layer-shell overlay uses it")
)]
pub fn draw_scene(
    ui: &mut egui::Ui,
    scene: &OverlayScene,
    screen: egui::Vec2,
    monitor: Option<&XMonitor>,
) {
    let ctx = ui.ctx().clone();

    if let Some(snapit) = &scene.snapit {
        let placed: Vec<TileLabel> = snapit
            .labels
            .iter()
            .map(|label| TileLabel {
                position: to_surface(label.position, monitor, screen, snapit.scale),
                ..label.clone()
            })
            .collect();
        draw_tile_labels(ui, &placed);
    }

    if !scene.rewards.is_empty() {
        egui::Area::new(egui::Id::unique("wfinfo-overlay-rewards"))
            .fixed_pos(REWARD_OVERLAY_POSITION)
            .fade_in(false)
            .interactable(false)
            .show(&ctx, |ui| draw_reward_overlay(ui, &scene.rewards));
    }

    if let Some(view) = &scene.status {
        egui::Area::new(egui::Id::unique("wfinfo-overlay-status"))
            .fixed_pos(status_pill_position(screen))
            .fade_in(false)
            .interactable(false)
            .show(&ctx, |ui| {
                ui.set_width(STATUS_PILL_SIZE.x);
                widgets::status_pill(ui, view);
            });
    }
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
                    reward_card(ui, reward, RewardListStyle::MainWindow, inventory);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_pill_stays_clear_of_rewards_and_on_screen() {
        let wide = status_pill_position(egui::vec2(2560.0, 1440.0));
        assert_eq!(wide, egui::pos2((2560.0 - STATUS_PILL_SIZE.x) / 2.0, 16.0));

        let narrow = status_pill_position(egui::vec2(1280.0, 720.0));
        // Too narrow to clear the cards: the pill stays inside the monitor.
        assert_eq!(narrow.x, 1280.0 - STATUS_PILL_SIZE.x - 16.0);
    }

    #[test]
    fn empty_scene_is_empty() {
        assert!(OverlayScene::default().is_empty());
        let scene = OverlayScene {
            snapit: Some(SnapLabels {
                labels: Vec::new(),
                scale: 1.0,
            }),
            ..OverlayScene::default()
        };
        assert!(!scene.is_empty());
        // Knowing the monitor alone shows nothing.
        let scene = OverlayScene {
            monitor: Some(XMonitor {
                name: "DP-1".to_string(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }),
            ..OverlayScene::default()
        };
        assert!(scene.is_empty());
    }

    #[test]
    fn x_pixels_map_onto_the_monitor_surface() {
        let right = XMonitor {
            name: "HDMI-A-1".to_string(),
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let screen = egui::vec2(1920.0, 1080.0);
        assert_eq!(
            to_surface(egui::pos2(2020.0, 50.0), Some(&right), screen, 1.0),
            egui::pos2(100.0, 50.0)
        );
        // XWayland at 2x physical pixels, surface in logical points.
        let scaled = XMonitor {
            width: 3840,
            height: 2160,
            x: 0,
            ..right
        };
        assert_eq!(
            to_surface(egui::pos2(200.0, 100.0), Some(&scaled), screen, 2.0),
            egui::pos2(100.0, 50.0)
        );
        assert_eq!(
            to_surface(egui::pos2(200.0, 100.0), None, screen, 2.0),
            egui::pos2(100.0, 50.0)
        );
    }

    fn status(stage: crate::ui::state::ScanStage, next_change: Option<Duration>) -> StatusView {
        StatusView {
            stage,
            tone: Tone::Neutral,
            glyph: "",
            label: String::new(),
            detail: String::new(),
            countdown: None,
            next_change,
        }
    }

    fn reward(name: &str) -> Reward {
        Reward {
            name: name.to_string(),
            item_name: name.to_string(),
            ownership: None,
            platinum: 1.0,
            ducats: 0,
            is_best: false,
            set_info: String::new(),
            slot: 0,
        }
    }

    #[test]
    fn scene_shows_rewards_until_they_time_out() {
        use crate::ui::state::ScanStage;
        let ui = OverlayUi {
            enabled: true,
            ..OverlayUi::default()
        };
        let at = Instant::now();
        let shown = ShownRewards {
            rewards: vec![reward("Forma Blueprint")],
            at,
        };
        let waiting = status(ScanStage::Waiting, None);

        let (scene, next) = compose_scene(&ui, Some(&shown), waiting.clone(), at);
        assert_eq!(scene.rewards, shown.rewards);
        assert_eq!(scene.status, None);
        assert_eq!(next, Some(REWARD_OVERLAY_TIMEOUT));

        let later = at + Duration::from_secs(4);
        let (_, next) = compose_scene(&ui, Some(&shown), waiting.clone(), later);
        assert_eq!(next, Some(Duration::from_secs(6)));

        let expired = at + REWARD_OVERLAY_TIMEOUT;
        let (scene, next) = compose_scene(&ui, Some(&shown), waiting, expired);
        assert!(scene.is_empty());
        assert_eq!(next, None);
    }

    #[test]
    fn scene_follows_the_status_and_the_switch() {
        use crate::ui::state::ScanStage;
        let mut ui = OverlayUi {
            enabled: true,
            ..OverlayUi::default()
        };
        let now = Instant::now();
        let scanning = status(ScanStage::Scanning, Some(Duration::from_millis(100)));

        let (scene, next) = compose_scene(&ui, None, scanning.clone(), now);
        assert_eq!(scene.status, Some(scanning.clone()));
        assert_eq!(next, Some(Duration::from_millis(100)));

        ui.enabled = false;
        let (scene, next) = compose_scene(&ui, None, scanning, now);
        assert!(scene.is_empty());
        assert_eq!(next, None);
    }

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
        state.set_rewards(rewards.clone(), Instant::now());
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
}
