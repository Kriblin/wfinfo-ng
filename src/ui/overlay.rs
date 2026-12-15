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
    /// Where their cards go on the screen.
    pub placement: RewardPlacement,
}

/// Where the reward cards go on the screen: each below the name of its reward.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RewardPlacement {
    /// The top centre of each reward's card, in the order of the rewards, in X pixels (the
    /// coordinates of [`XMonitor`]).
    pub anchors: Vec<egui::Pos2>,
    /// X pixels per point of the capture, to place the cards when the monitor is not known.
    pub scale: f32,
}

/// How long the reward cards stay over the game after a scan.
pub const REWARD_OVERLAY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct OverlayState {
    pub rewards: Vec<Reward>,
    pub placement: RewardPlacement,
    pub last_update: Option<Instant>,
}

impl OverlayState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows `rewards`, found by a scan at `at`, with their cards at `placement`.
    pub fn set_rewards(&mut self, rewards: Vec<Reward>, placement: RewardPlacement, at: Instant) {
        self.rewards = rewards;
        self.placement = placement;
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

/// Height an overlay reward card takes at most, in points.
pub const REWARD_CARD_HEIGHT: f32 = 240.0;

/// Space between two overlay reward cards, in points.
const REWARD_CARD_GAP: f32 = 8.0;

/// Size of the status pill over the game.
pub const STATUS_PILL_SIZE: egui::Vec2 = egui::vec2(400.0, 44.0);

/// Where the status pill goes: centred at the top, inside the monitor.
pub fn status_pill_position(monitor: egui::Vec2) -> egui::Pos2 {
    egui::pos2(((monitor.x - STATUS_PILL_SIZE.x) / 2.0).max(0.0), 16.0)
}

/// The top-left corner of each reward card, for cards whose top centres are at `anchors`
/// (in points, from left to right), inside `screen`.
///
/// At a small in-game UI scale the reward names are closer together than the cards are wide:
/// then the cards are spread evenly around the middle of the anchors so they don't overlap.
pub fn card_positions(anchors: &[egui::Pos2], screen: egui::Rect) -> Vec<egui::Pos2> {
    let step = REWARD_CARD_WIDTH + REWARD_CARD_GAP;
    let crowded = anchors.windows(2).any(|pair| pair[1].x - pair[0].x < step);
    let middle = anchors.iter().map(|anchor| anchor.x).sum::<f32>() / anchors.len().max(1) as f32;
    let first = middle - (anchors.len().saturating_sub(1)) as f32 * step / 2.0;
    anchors
        .iter()
        .enumerate()
        .map(|(index, anchor)| {
            let centre = if crowded {
                first + index as f32 * step
            } else {
                anchor.x
            };
            let left = centre - REWARD_CARD_WIDTH / 2.0;
            let right_most = (screen.max.x - REWARD_CARD_WIDTH).max(screen.min.x);
            let top_most = (screen.max.y - REWARD_CARD_HEIGHT).max(screen.min.y);
            egui::pos2(
                left.clamp(screen.min.x, right_most),
                anchor.y.clamp(screen.min.y, top_most),
            )
        })
        .collect()
}

/// Draws each of `rewards` as an overlay card with its top-left corner at the matching
/// position, in the coordinates of `ui`.
pub fn draw_placed_rewards(ui: &mut egui::Ui, rewards: &[Reward], positions: &[egui::Pos2]) {
    for (index, (reward, position)) in rewards.iter().zip(positions).enumerate() {
        let rect =
            egui::Rect::from_min_size(*position, egui::vec2(REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT));
        ui.push_id(index, |ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                reward_card(ui, reward, RewardListStyle::Overlay, None);
            });
        });
    }
}

/// Everything drawn over the game at one time, for a backend that draws all overlays on one
/// fullscreen surface (see [`OverlaySink`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverlayScene {
    /// The status pill, when it shows in game.
    pub status: Option<StatusView>,
    /// The reward cards; empty when none are shown.
    pub rewards: Vec<Reward>,
    /// Where the reward cards go.
    pub reward_placement: RewardPlacement,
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
    /// Where their cards go on the screen.
    pub placement: RewardPlacement,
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
    let (rewards, reward_placement) = rewards
        .and_then(|shown| {
            let remaining =
                REWARD_OVERLAY_TIMEOUT.checked_sub(now.saturating_duration_since(shown.at))?;
            (!remaining.is_zero() && !shown.rewards.is_empty()).then_some((shown, remaining))
        })
        .map_or_else(Default::default, |(shown, remaining)| {
            next = Some(next.map_or(remaining, |next| next.min(remaining)));
            (shown.rewards.clone(), shown.placement.clone())
        });
    let scene = OverlayScene {
        status,
        rewards,
        reward_placement,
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
        let placement = &scene.reward_placement;
        let anchors: Vec<egui::Pos2> = placement
            .anchors
            .iter()
            .map(|anchor| to_surface(*anchor, monitor, screen, placement.scale))
            .collect();
        let positions = card_positions(
            &anchors,
            egui::Rect::from_min_size(egui::Pos2::ZERO, screen),
        );
        // One area over the whole surface, so the cards are drawn above the Snap-it labels.
        egui::Area::new(egui::Id::unique("wfinfo-overlay-rewards"))
            .fixed_pos(egui::Pos2::ZERO)
            .fade_in(false)
            .interactable(false)
            .show(&ctx, |ui| {
                draw_placed_rewards(ui, &scene.rewards, &positions);
            });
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
    fn status_pill_is_centred_on_screen() {
        let wide = status_pill_position(egui::vec2(2560.0, 1440.0));
        assert_eq!(wide, egui::pos2((2560.0 - STATUS_PILL_SIZE.x) / 2.0, 16.0));
        let tiny = status_pill_position(egui::vec2(300.0, 200.0));
        assert_eq!(tiny.x, 0.0);
    }

    #[test]
    fn cards_hang_centred_below_their_anchors() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        let anchors = [egui::pos2(597.0, 491.0), egui::pos2(839.0, 491.0)];
        let positions = card_positions(&anchors, screen);
        assert_eq!(
            positions,
            vec![egui::pos2(497.0, 491.0), egui::pos2(739.0, 491.0)]
        );
    }

    #[test]
    fn crowded_cards_are_spread_around_their_middle() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1920.0, 1080.0));
        // Half UI scale: the names are 121 px apart, the cards 208.
        let anchors: Vec<_> = (0..4)
            .map(|index| egui::pos2(778.5 + 121.0 * index as f32, 515.0))
            .collect();
        let positions = card_positions(&anchors, screen);
        let step = REWARD_CARD_WIDTH + REWARD_CARD_GAP;
        for pair in positions.windows(2) {
            assert_eq!(pair[1].x - pair[0].x, step);
        }
        // Still centred where the names are.
        let middle = (positions[0].x + positions[3].x) / 2.0 + REWARD_CARD_WIDTH / 2.0;
        assert_eq!(middle, 960.0);
    }

    #[test]
    fn cards_stay_on_screen() {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 600.0));
        let positions = card_positions(&[egui::pos2(20.0, 500.0)], screen);
        assert_eq!(positions, vec![egui::pos2(0.0, 600.0 - REWARD_CARD_HEIGHT)]);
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
            placement: RewardPlacement {
                anchors: vec![egui::pos2(960.0, 491.0)],
                scale: 1.0,
            },
            at,
        };
        let waiting = status(ScanStage::Waiting, None);

        let (scene, next) = compose_scene(&ui, Some(&shown), waiting.clone(), at);
        assert_eq!(scene.rewards, shown.rewards);
        assert_eq!(scene.reward_placement, shown.placement);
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
        state.set_rewards(rewards.clone(), RewardPlacement::default(), Instant::now());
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
