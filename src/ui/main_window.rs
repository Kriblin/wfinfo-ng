use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use eframe::egui;
use log::debug;

use crate::{
    capture::{
        monitors::{XMonitor, image_to_screen, monitor_of_rect, x_monitors},
        source::find_window_by_title,
    },
    config::{CaptureMode, Config},
    database::Database,
    market::MarketHandle,
    ui::{
        auto_add::{AutoAddApp, AutoAddState},
        inventory::InventoryApp,
        market::MarketApp,
        overlay::{
            OverlaySink, OverlayState, OverlayUi, REWARD_CARD_HEIGHT, REWARD_CARD_WIDTH,
            REWARD_OVERLAY_TIMEOUT, RewardPlacement, RewardScan, STATUS_PILL_SIZE, ShownRewards,
            SnapLabels, card_positions, draw_placed_rewards, draw_reward_list, refresh_ownership,
            status_pill_position,
        },
        settings::SettingsApp,
        snapit::{
            SnapCapture, SnapItApp, TileLabel, draw_tile_labels, overlay_bounds, tile_labels,
        },
        state::{
            InventoryState, LastCaptureState, MainUiState, ScanStatus, WindowCaptureState,
            WindowTitleState,
        },
        theme::{self, Tone, palette, widgets},
    },
};

pub struct MainApp {
    overlay_state: OverlayState,
    last_capture_state: LastCaptureState,
    reward_receiver: mpsc::Receiver<RewardScan>,
    ui_state: MainUiState,
    window_title_state: WindowTitleState,
    window_capture_state: WindowCaptureState,
    window_title_input: String,
    capture_mode: CaptureMode,
    scan_hotkey: String,
    snapit_hotkey: String,
    overlay_enabled: bool,
    overlay_active: bool,
    settings_open: Arc<AtomicBool>,
    settings_app: Arc<Mutex<SettingsApp>>,
    database: Arc<Database>,
    inventory: InventoryState,
    /// Inventory revision the shown reward ownership was computed from.
    ownership_revision: u64,
    inventory_open: Arc<AtomicBool>,
    inventory_app: Arc<Mutex<InventoryApp>>,
    market_open: Arc<AtomicBool>,
    market_app: Arc<Mutex<MarketApp>>,
    snapit_receiver: Option<mpsc::Receiver<SnapCapture>>,
    snapit_open: Arc<AtomicBool>,
    snapit_app: Arc<Mutex<SnapItApp>>,
    /// When the tile labels of the last Snap-it were shown, while they are visible.
    snapit_overlay_since: Option<Instant>,
    auto_add: AutoAddState,
    auto_add_open: Arc<AtomicBool>,
    auto_add_app: Arc<Mutex<AutoAddApp>>,
    last_window_check: std::time::Instant,
    /// Draws the overlays in place of egui viewports, such as on a Wayland layer surface.
    overlay_sink: Option<Arc<dyn OverlaySink>>,
    /// The monitor the game is on, for the overlay sink; checked with the window.
    game_monitor: Option<XMonitor>,
    /// Whether the user was told that the overlay sink stopped.
    overlay_sink_failure_shown: bool,
}

/// A transparent, click-through window that stays above the game.
///
/// "Always on top" is not enough: window managers such as KWin stack an active fullscreen
/// window above it, so the overlay disappears as soon as the game is clicked. On X11 (which
/// includes XWayland) the window is therefore override-redirect: the window manager leaves it
/// alone, keeps it above all managed windows and uses its exact position. Native Wayland
/// ignores both settings; there an [`OverlaySink`] on a layer surface draws the overlays.
fn overlay_viewport(title: &str) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(title)
        .with_always_on_top()
        .with_decorations(false)
        .with_transparent(true)
        .with_mouse_passthrough(true)
        .with_taskbar(false)
        .with_override_redirect(true)
}

/// How long the Snap-it labels stay over the inventory tiles.
const SNAPIT_OVERLAY_TIMEOUT: Duration = Duration::from_secs(15);

/// The monitors of the X server, or none if they cannot be listed.
fn list_monitors() -> Vec<XMonitor> {
    x_monitors().unwrap_or_else(|error| {
        debug!("Cannot list the monitors: {error:#}");
        Vec::new()
    })
}

/// The monitor with most of the game `window`, in window capture mode.
fn monitor_of_window(window: &xcap::Window) -> Option<XMonitor> {
    let rect = (
        window.x().ok()?,
        window.y().ok()?,
        window.width().ok()?,
        window.height().ok()?,
    );
    monitor_of_rect(&list_monitors(), rect).cloned()
}

/// The first monitor, which monitor capture mode captures.
fn first_monitor() -> Option<XMonitor> {
    list_monitors().into_iter().next()
}

/// Places the Snap-it `labels` of `capture` on the screen, in X pixels. `monitor` is the
/// captured monitor in monitor capture mode (see [`image_to_screen`]).
fn snap_labels_on_screen(
    capture: &SnapCapture,
    labels: Vec<TileLabel>,
    monitor: Option<&XMonitor>,
) -> SnapLabels {
    let scale = capture.origin.scale.max(0.1);
    let image = (capture.result.image_width, capture.result.image_height);
    let to_screen = image_to_screen(capture.origin, image, monitor);
    SnapLabels {
        labels: labels
            .into_iter()
            .map(|label| {
                // `tile_labels` gives positions in points; the image is in pixels.
                let (x, y) = to_screen((label.position.x * scale, label.position.y * scale));
                TileLabel {
                    position: egui::pos2(x, y),
                    ..label
                }
            })
            .collect(),
        scale,
    }
}

/// Where the reward overlay window goes and how big it is, in global points, and where each card
/// is inside it: one window from the first card to the last.
fn reward_window_layout(placement: &RewardPlacement) -> (egui::Pos2, egui::Vec2, Vec<egui::Pos2>) {
    let scale = placement.scale.max(0.1);
    let anchors: Vec<egui::Pos2> = placement
        .anchors
        .iter()
        .map(|anchor| (anchor.to_vec2() / scale).to_pos2())
        .collect();
    let positions = card_positions(&anchors, egui::Rect::EVERYTHING);
    let Some(origin) = positions.iter().copied().reduce(egui::Pos2::min) else {
        return (egui::Pos2::ZERO, egui::Vec2::ZERO, Vec::new());
    };
    let far = positions.iter().copied().fold(origin, egui::Pos2::max);
    let size = far - origin + egui::vec2(REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT);
    let cards = positions
        .iter()
        .map(|position| (*position - origin).to_pos2())
        .collect();
    (origin, size, cards)
}

/// A secondary window of the app, such as the inventory.
struct ToolWindow<A> {
    id: &'static str,
    title: &'static str,
    size: [f32; 2],
    open: Arc<AtomicBool>,
    app: Arc<Mutex<A>>,
    draw: fn(&mut A, &mut egui::Ui),
}

impl<A: Send + 'static> ToolWindow<A> {
    /// Shows the window while it is open. The window lays out its own panels on a filled
    /// background.
    fn show(self, ctx: &egui::Context) {
        if !self.open.load(Ordering::SeqCst) {
            return;
        }
        let builder = egui::ViewportBuilder::default()
            .with_title(self.title)
            .with_inner_size(self.size);
        let Self {
            id,
            title,
            open,
            app,
            draw,
            ..
        } = self;
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of(id),
            builder,
            move |viewport_ui, _class| {
                if viewport_ui
                    .ctx()
                    .input(|input| input.viewport().close_requested())
                {
                    open.store(false, Ordering::SeqCst);
                    viewport_ui.ctx().request_repaint();
                    return;
                }
                viewport_ui
                    .painter()
                    .rect_filled(viewport_ui.max_rect(), 0.0, palette::BG);
                match app.lock() {
                    Ok(mut app) => draw(&mut app, viewport_ui),
                    Err(_) => {
                        widgets::banner(
                            viewport_ui,
                            Tone::Error,
                            &format!("{title} is unavailable after an internal error."),
                        );
                    }
                }
            },
        );
    }
}

impl MainApp {
    #[expect(
        clippy::too_many_arguments,
        reason = "the app takes ownership of each part it runs; a struct would repeat its fields"
    )]
    pub fn new(
        reward_receiver: mpsc::Receiver<RewardScan>,
        scan: ScanStatus,
        window_title_state: WindowTitleState,
        window_capture_state: WindowCaptureState,
        config: &Config,
        database: Arc<Database>,
        inventory: InventoryState,
        auto_add: AutoAddState,
        config_path: PathBuf,
    ) -> Self {
        let capture_mode = config.capture_mode.clone();
        let window_title_input = window_title_state.get();
        if capture_mode == CaptureMode::Monitor {
            window_capture_state.set_found("Primary Monitor".to_string());
        }

        let market = MarketHandle::spawn(config.market_platform, config.market_crossplay);

        Self {
            overlay_state: OverlayState::new(),
            last_capture_state: LastCaptureState::default(),
            reward_receiver,
            ui_state: MainUiState::new(scan),
            window_title_state,
            window_capture_state,
            window_title_input,
            capture_mode,
            scan_hotkey: config.hotkey.clone(),
            snapit_hotkey: config.snapit_hotkey.clone(),
            overlay_enabled: true,
            overlay_active: false,
            settings_open: Arc::new(AtomicBool::new(false)),
            settings_app: Arc::new(Mutex::new(SettingsApp::new(config_path))),
            inventory_app: Arc::new(Mutex::new(InventoryApp::new(
                Arc::clone(&database),
                inventory.clone(),
                market.clone(),
            ))),
            market_open: Arc::new(AtomicBool::new(false)),
            market_app: Arc::new(Mutex::new(MarketApp::new(market))),
            ownership_revision: inventory.revision(),
            snapit_receiver: None,
            snapit_open: Arc::new(AtomicBool::new(false)),
            snapit_app: Arc::new(Mutex::new(
                SnapItApp::new(Arc::clone(&database), inventory.clone())
                    .with_hotkey(config.snapit_hotkey.clone()),
            )),
            snapit_overlay_since: None,
            auto_add_open: Arc::new(AtomicBool::new(false)),
            auto_add_app: Arc::new(Mutex::new(AutoAddApp::new(
                auto_add.clone(),
                inventory.clone(),
                Arc::clone(&database),
            ))),
            auto_add,
            database,
            inventory,
            inventory_open: Arc::new(AtomicBool::new(false)),
            last_window_check: std::time::Instant::now(),
            overlay_sink: None,
            game_monitor: None,
            overlay_sink_failure_shown: false,
        }
    }

    /// Draws the overlays with `sink` instead of in egui viewports.
    pub fn with_overlay_sink(mut self, sink: Arc<dyn OverlaySink>) -> Self {
        self.overlay_sink = Some(sink);
        self
    }

    /// Receives Snap-it results from the capture thread.
    pub fn with_snapit_receiver(mut self, receiver: mpsc::Receiver<SnapCapture>) -> Self {
        self.snapit_receiver = Some(receiver);
        self
    }

    /// Shows a new Snap-it result in its window and over the inventory tiles.
    fn receive_snapit(&mut self, ctx: &egui::Context) {
        let Some(capture) = self
            .snapit_receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        else {
            return;
        };
        if let Ok(mut app) = self.snapit_app.lock() {
            app.set_capture(capture);
        }
        self.snapit_open.store(true, Ordering::SeqCst);
        self.snapit_overlay_since = Some(Instant::now());
        ctx.request_repaint();
    }

    /// Recomputes reward ownership if the inventory changed since it was last computed.
    fn sync_ownership(&mut self) {
        let revision = self.inventory.revision();
        if revision == self.ownership_revision {
            return;
        }
        self.ownership_revision = revision;
        if let Some(rewards) = self.last_capture_state.rewards_mut() {
            refresh_ownership(rewards, &self.database, &self.inventory);
        }
        refresh_ownership(
            &mut self.overlay_state.rewards,
            &self.database,
            &self.inventory,
        );
    }

    /// Wordmark, hotkeys and the buttons that open the other windows.
    fn draw_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // The wordmark: a small gold chamfer and the name in the display face.
            let (mark, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
            ui.painter().add(egui::Shape::convex_polygon(
                widgets::chamfer_points(mark, 3.0),
                palette::GOLD,
                egui::Stroke::NONE,
            ));
            ui.label(
                egui::RichText::new("WFINFO")
                    .font(theme::display(20.0))
                    .color(palette::TEXT)
                    .extra_letter_spacing(2.0),
            );
            ui.add_space(16.0);
            widgets::hotkey_hint(ui, &self.scan_hotkey, "scan");
            ui.add_space(4.0);
            widgets::hotkey_hint(ui, &self.snapit_hotkey, "Snap-it");

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(widgets::quiet_button("Settings")).clicked() {
                    self.ui_state.open_settings();
                    self.settings_open.store(true, Ordering::SeqCst);
                }
                let queued = self.auto_add.len();
                let auto_add_label = if queued > 0 {
                    format!("Auto add ({queued})")
                } else {
                    "Auto add".to_string()
                };
                if ui
                    .add(widgets::quiet_button(&auto_add_label))
                    .on_hover_text("Add the rewards you picked to the inventory")
                    .clicked()
                {
                    self.auto_add_open.store(true, Ordering::SeqCst);
                }
                if ui
                    .add(widgets::quiet_button("Market"))
                    .on_hover_text("Your warframe.market orders")
                    .clicked()
                {
                    self.market_open.store(true, Ordering::SeqCst);
                }
                if ui
                    .add(widgets::quiet_button("Snap-it"))
                    .on_hover_text("Results of the last inventory scan")
                    .clicked()
                {
                    self.snapit_open.store(true, Ordering::SeqCst);
                }
                if ui
                    .add(widgets::quiet_button("Inventory"))
                    .on_hover_text("Your prime parts and sets")
                    .clicked()
                {
                    self.inventory_open.store(true, Ordering::SeqCst);
                }
            });
        });
    }

    /// Detection pipeline, capture source and the overlay switch.
    fn draw_status_strip(&mut self, ui: &mut egui::Ui, view: &crate::ui::state::StatusView) {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::toggle(ui, &mut self.overlay_enabled, "Overlay")
                    .on_hover_text("Show values and the status over the game")
                    .changed()
                    && !self.overlay_enabled
                {
                    self.overlay_active = false;
                    self.overlay_state.rewards.clear();
                    ui.ctx().request_repaint();
                }
                let mut auto_add = self.auto_add.is_enabled();
                if widgets::toggle(ui, &mut auto_add, "Auto add")
                    .on_hover_text(
                        "Queue each relic's rewards to add your pick to the inventory. Applies \
                         until restart; Settings keeps it.",
                    )
                    .changed()
                {
                    self.auto_add.set_enabled(auto_add);
                }
                ui.separator();
                self.draw_capture_chip(ui);
                ui.separator();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    widgets::status_pipeline(ui, view);
                });
            });
        });
    }

    /// Shows whether the game window was found; a click opens the capture source settings.
    fn draw_capture_chip(&mut self, ui: &mut egui::Ui) {
        let found = self.window_capture_state.is_found();
        let (glyph, color) = if found {
            ("◉", palette::GREEN)
        } else {
            ("✕", palette::RED)
        };
        let mut job = egui::text::LayoutJob::default();
        job.append(
            glyph,
            0.0,
            egui::TextFormat::simple(theme::body(13.0), color),
        );
        job.append(
            &self.window_capture_state.status_label(),
            6.0,
            egui::TextFormat::simple(
                theme::body(13.0),
                if found { palette::MUTED } else { palette::RED },
            ),
        );
        let response = ui
            .add(egui::Button::new(job).frame_when_inactive(false))
            .on_hover_text("Capture source");

        egui::Popup::menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(280.0);
                widgets::section_label(ui, "Capture source");
                let mode = match self.capture_mode {
                    CaptureMode::Window => "Window",
                    CaptureMode::Monitor => "Primary monitor",
                };
                ui.label(egui::RichText::new(format!("Mode: {mode}")).color(palette::MUTED));
                ui.label("Window title");
                ui.horizontal(|ui| {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.window_title_input)
                            .desired_width(180.0),
                    );
                    if response.changed() {
                        let new_title = self.window_title_input.trim().to_string();
                        debug!("Window title changed to {new_title}");
                        self.window_title_state.set(new_title.clone());
                        if self.capture_mode == CaptureMode::Window {
                            self.window_capture_state.set_not_found(new_title);
                        }
                    }
                    if ui.button("Find").clicked() {
                        match self.capture_mode {
                            CaptureMode::Window => {
                                find_window_by_title(
                                    &self.window_title_state.get(),
                                    &self.window_capture_state,
                                );
                            }
                            CaptureMode::Monitor => self
                                .window_capture_state
                                .set_found("Primary Monitor".to_string()),
                        }
                    }
                });
                ui.label(
                    egui::RichText::new("Applies until restart. Settings stores it for good.")
                        .font(theme::body(12.0))
                        .color(palette::MUTED),
                );
            });
    }

    /// The rewards of the last relic, or how to get some.
    fn draw_last_capture(&mut self, ui: &mut egui::Ui) {
        widgets::section_label(ui, "Last relic");
        ui.add_space(4.0);
        let scan_hint = [(self.scan_hotkey.as_str(), "scan now")];
        let log_problem = self.ui_state.scan.log_problem();
        match self.last_capture_state.rewards() {
            Some([]) => widgets::empty_state(
                ui,
                "No rewards recognised",
                "Make sure the reward screen is fully visible, then scan again.",
                &scan_hint,
            ),
            Some(rewards) => {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        draw_reward_list(ui, rewards, Some(&self.inventory));
                    });
            }
            None if log_problem.is_some() => widgets::empty_state(
                ui,
                "No relic yet",
                &format!(
                    "Could not read the game log: {}. Check its path in Settings.",
                    log_problem.as_deref().unwrap_or_default()
                ),
                &scan_hint,
            ),
            None if self.ui_state.scan.log_watched() => widgets::empty_state(
                ui,
                "No relic yet",
                "Open a relic reward screen: the scan starts by itself.",
                &scan_hint,
            ),
            None => widgets::empty_state(
                ui,
                "No relic yet",
                "Set the game log in Settings to scan reward screens automatically.",
                &scan_hint,
            ),
        }
    }

    fn draw_errors(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = self.ui_state.last_error.clone()
            && widgets::banner(ui, Tone::Error, &error)
        {
            self.ui_state.last_error = None;
        }
        if let Some(error) = self.inventory.last_error()
            && widgets::banner(ui, Tone::Error, &error)
        {
            self.inventory.clear_error();
        }
    }

    fn show_tool_windows(&self, ctx: &egui::Context) {
        ToolWindow {
            id: "wfinfo-settings",
            title: "WFinfo-rs Settings",
            size: [820.0, 560.0],
            open: Arc::clone(&self.settings_open),
            app: Arc::clone(&self.settings_app),
            draw: SettingsApp::ui,
        }
        .show(ctx);
        ToolWindow {
            id: "wfinfo-inventory",
            title: "WFinfo-rs Inventory",
            size: [1180.0, 740.0],
            open: Arc::clone(&self.inventory_open),
            app: Arc::clone(&self.inventory_app),
            draw: InventoryApp::ui,
        }
        .show(ctx);
        ToolWindow {
            id: "wfinfo-auto-add",
            title: "WFinfo-rs Auto Add",
            size: [560.0, 640.0],
            open: Arc::clone(&self.auto_add_open),
            app: Arc::clone(&self.auto_add_app),
            draw: AutoAddApp::ui,
        }
        .show(ctx);
        ToolWindow {
            id: "wfinfo-market",
            title: "WFinfo-rs Market",
            size: [820.0, 560.0],
            open: Arc::clone(&self.market_open),
            app: Arc::clone(&self.market_app),
            draw: MarketApp::ui,
        }
        .show(ctx);
        ToolWindow {
            id: "wfinfo-snapit",
            title: "WFinfo-rs Snap-it",
            size: [820.0, 560.0],
            open: Arc::clone(&self.snapit_open),
            app: Arc::clone(&self.snapit_app),
            draw: SnapItApp::ui,
        }
        .show(ctx);
    }

    /// Sends what the overlays show now to the [`OverlaySink`], if there is one.
    ///
    /// Called from `logic`, which eframe also runs while the main window is hidden, such as
    /// behind the fullscreen game; `ui` is not.
    ///
    /// The sink follows the scan status itself and gets the rewards from the scan thread too, so
    /// only what the main window decides is late while the window is hidden.
    fn update_overlay_sink(&mut self) {
        let Some(sink) = self.live_overlay_sink() else {
            return;
        };
        sink.set_ui(self.overlay_ui());
        if let Some(at) = self.overlay_state.last_update {
            // The ownership may have changed in the inventory since the scan.
            sink.show_rewards(ShownRewards {
                rewards: self.overlay_state.rewards.clone(),
                placement: self.overlay_state.placement.clone(),
                at,
            });
        }
    }

    /// The overlay sink while it still draws. Once it stops, the user is told once and the
    /// overlay windows take over.
    fn live_overlay_sink(&mut self) -> Option<Arc<dyn OverlaySink>> {
        let sink = self.overlay_sink.as_ref()?;
        if sink.is_alive() {
            return Some(Arc::clone(sink));
        }
        if !self.overlay_sink_failure_shown {
            self.overlay_sink_failure_shown = true;
            self.ui_state.last_error = Some(
                "The in-game overlay stopped working and is shown as plain windows now. \
                 Restart WFinfo-rs to get it back; the log has the details."
                    .to_string(),
            );
        }
        None
    }

    /// What the main window decides about the overlays, for an [`OverlaySink`].
    fn overlay_ui(&self) -> OverlayUi {
        let snapit = if self.snapit_overlay_since.is_some()
            && let Ok(snapit_app) = self.snapit_app.lock()
            && let Some(capture) = snapit_app.capture()
            && !capture.result.items.is_empty()
        {
            let labels = self
                .inventory
                .read(|inventory| tile_labels(capture, inventory, &self.database));
            let captured_monitor = (self.capture_mode == CaptureMode::Monitor)
                .then_some(self.game_monitor.as_ref())
                .flatten();
            Some(snap_labels_on_screen(capture, labels, captured_monitor))
        } else {
            None
        };
        OverlayUi {
            enabled: self.overlay_enabled,
            snapit,
            monitor: self.game_monitor.clone(),
        }
    }

    /// The overlays over the game: the status pill, reward cards and Snap-it labels.
    fn show_overlays(&self, ctx: &egui::Context, show_status: bool) {
        // A live sink is updated in `logic` instead.
        let sink_draws = self
            .overlay_sink
            .as_ref()
            .is_some_and(|sink| sink.is_alive());
        if sink_draws || !self.overlay_enabled {
            return;
        }

        if show_status {
            let monitor = ctx.input(|input| input.viewport().monitor_size);
            let position = monitor.map_or(egui::pos2(16.0, 16.0), status_pill_position);
            let status = self.ui_state.scan.clone();
            ctx.show_viewport_deferred(
                egui::ViewportId::from_hash_of("wfinfo-status"),
                overlay_viewport("WFinfo-rs Status")
                    .with_position(position)
                    .with_inner_size(STATUS_PILL_SIZE),
                move |viewport_ui, _class| {
                    let view = status.view(Instant::now());
                    if let Some(next) = view.next_change {
                        viewport_ui.ctx().request_repaint_after(next);
                    }
                    egui::CentralPanel::no_frame().show(viewport_ui, |ui| {
                        ui.set_width(ui.available_width());
                        widgets::status_pill(ui, &view);
                    });
                },
            );
        }

        if self.snapit_overlay_since.is_some()
            && let Ok(snapit_app) = self.snapit_app.lock()
            && let Some(capture) = snapit_app.capture()
            && !capture.result.items.is_empty()
        {
            let labels = self
                .inventory
                .read(|inventory| tile_labels(capture, inventory, &self.database));
            let (position, size) = overlay_bounds(capture);
            // Native Wayland ignores window positions and "always on top"; the app runs on
            // X11/XWayland where it can (see `prefer_x11_backend`) so the labels line up.
            let labels_builder = overlay_viewport("WFinfo-rs Snap-it Labels")
                .with_position(position)
                .with_inner_size(size);

            ctx.show_viewport_deferred(
                egui::ViewportId::from_hash_of("wfinfo-snapit-overlay"),
                labels_builder,
                move |viewport_ui, _class| {
                    egui::CentralPanel::no_frame()
                        .show(viewport_ui, |ui| draw_tile_labels(ui, &labels));
                },
            );
        }

        if self.overlay_active && !self.overlay_state.rewards.is_empty() {
            let rewards = self.overlay_state.rewards.clone();
            let (position, size, cards) = reward_window_layout(&self.overlay_state.placement);
            let overlay_builder = overlay_viewport("WFinfo-rs Overlay")
                .with_position(position)
                .with_inner_size(size);

            ctx.show_viewport_deferred(
                egui::ViewportId::from_hash_of("wfinfo-overlay"),
                overlay_builder,
                move |viewport_ui, _class| {
                    egui::CentralPanel::no_frame().show(viewport_ui, |ui| {
                        draw_placed_rewards(ui, &rewards, &cards);
                    });
                },
            );
        }
    }
}

impl eframe::App for MainApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let check_interval = Duration::from_secs(3);
        let elapsed = self.last_window_check.elapsed();
        // The game's monitor is only needed by the overlay sink; in monitor mode it is the
        // only reason to check.
        if self.capture_mode == CaptureMode::Window || self.overlay_sink.is_some() {
            if elapsed >= check_interval {
                let window = (self.capture_mode == CaptureMode::Window).then(|| {
                    let current_title = self.window_title_state.get();
                    find_window_by_title(&current_title, &self.window_capture_state)
                });
                if self.overlay_sink.is_some() {
                    let monitor = match &window {
                        Some(window) => window.as_ref().and_then(monitor_of_window),
                        None => first_monitor(),
                    };
                    if monitor != self.game_monitor {
                        debug!("Game monitor: {monitor:?}");
                        self.game_monitor = monitor;
                    }
                }
                self.last_window_check = std::time::Instant::now();
                ctx.request_repaint_after(check_interval);
            } else {
                ctx.request_repaint_after(check_interval.saturating_sub(elapsed));
            }
        }

        self.sync_ownership();
        self.receive_snapit(ctx);
        if self.auto_add.take_pending_show() {
            self.auto_add_open.store(true, Ordering::SeqCst);
            ctx.request_repaint();
        }

        if let Some(since) = self.snapit_overlay_since {
            let elapsed = since.elapsed();
            if elapsed >= SNAPIT_OVERLAY_TIMEOUT {
                self.snapit_overlay_since = None;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(SNAPIT_OVERLAY_TIMEOUT.saturating_sub(elapsed));
            }
        }

        let did_update = if let Ok(RewardScan {
            mut rewards,
            at,
            placement,
        }) = self.reward_receiver.try_recv()
        {
            refresh_ownership(&mut rewards, &self.database, &self.inventory);
            self.last_capture_state.update(rewards.clone());
            self.overlay_state.set_rewards(rewards, placement, at);
            true
        } else {
            false
        };

        if did_update {
            self.overlay_active = self.overlay_enabled && !self.overlay_state.rewards.is_empty();
            ctx.request_repaint();
            debug!(
                "Main UI received update: rewards_count={}, rewards={:?}, last_update_elapsed={:?}",
                self.overlay_state.rewards.len(),
                self.overlay_state.rewards,
                self.overlay_state.last_update.map(|time| time.elapsed()),
            );
        }

        if self.overlay_active
            && let Some(last_update) = self.overlay_state.last_update
        {
            let timeout = REWARD_OVERLAY_TIMEOUT;
            let elapsed = last_update.elapsed();
            if elapsed >= timeout {
                self.overlay_state.rewards.clear();
                self.overlay_active = false;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(timeout.saturating_sub(elapsed));
            }
        }

        self.update_overlay_sink();
    }

    /// Transparent, so the overlay windows show the game behind them. The main window paints
    /// its own background in [`Self::ui`].
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, palette::BG);

        // The inventory may have changed in the inventory window since `logic` ran.
        self.sync_ownership();

        let view = self.ui_state.scan.view(Instant::now());
        if let Some(next) = view.next_change {
            ui.ctx().request_repaint_after(next);
        }

        egui::Panel::top("main-header")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(14, 10)),
            )
            .show(ui, |ui| self.draw_header(ui));

        egui::Panel::bottom("main-status")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ui, |ui| self.draw_status_strip(ui, &view));

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.inner_margin(16))
            .show(ui, |ui| {
                self.draw_errors(ui);
                self.draw_last_capture(ui);
            });

        let ctx = ui.ctx().clone();
        self.show_tool_windows(&ctx);
        self.show_overlays(&ctx, view.shows_in_game());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{capture::source::CaptureOrigin, snapit::SnapResult};

    fn capture(origin: CaptureOrigin, image_width: u32, image_height: u32) -> SnapCapture {
        SnapCapture {
            result: SnapResult {
                items: Vec::new(),
                theme: crate::theme::Theme::Equinox,
                image_width,
                image_height,
            },
            origin,
        }
    }

    fn label(x: f32, y: f32) -> TileLabel {
        TileLabel {
            position: egui::pos2(x, y),
            text: String::new(),
            needed: false,
        }
    }

    #[test]
    fn reward_window_spans_the_cards_in_points() {
        // Two names 484 X pixels apart on a 2x monitor: 242 points apart in the window.
        let placement = RewardPlacement {
            anchors: vec![egui::pos2(1194.0, 982.0), egui::pos2(1678.0, 982.0)],
            scale: 2.0,
        };
        let (position, size, cards) = reward_window_layout(&placement);
        assert_eq!(position, egui::pos2(597.0 - REWARD_CARD_WIDTH / 2.0, 491.0));
        assert_eq!(
            size,
            egui::vec2(242.0 + REWARD_CARD_WIDTH, REWARD_CARD_HEIGHT)
        );
        assert_eq!(cards, vec![egui::pos2(0.0, 0.0), egui::pos2(242.0, 0.0)]);

        let (_, size, cards) = reward_window_layout(&RewardPlacement::default());
        assert_eq!(size, egui::Vec2::ZERO);
        assert!(cards.is_empty());
    }

    #[test]
    fn window_capture_labels_start_at_the_window() {
        let window = capture(
            CaptureOrigin {
                x: 1920,
                y: 0,
                scale: 1.0,
            },
            1920,
            1080,
        );
        let placed = snap_labels_on_screen(&window, vec![label(100.0, 50.0)], None);
        assert_eq!(placed.labels[0].position, egui::pos2(2020.0, 50.0));
    }

    #[test]
    fn monitor_capture_labels_are_stretched_over_the_monitor() {
        // xcap reports a 2x monitor at x=3840 as x=1920 and captures it at 3840x2160.
        let screen = capture(
            CaptureOrigin {
                x: 1920,
                y: 0,
                scale: 2.0,
            },
            3840,
            2160,
        );
        let monitor = XMonitor {
            name: "DP-2".to_string(),
            x: 3840,
            y: 0,
            width: 1920,
            height: 1080,
        };
        // A tile at image pixel (3000, 1000), which `tile_labels` gives in points.
        let placed = snap_labels_on_screen(&screen, vec![label(1500.0, 500.0)], Some(&monitor));
        assert_eq!(
            placed.labels[0].position,
            egui::pos2(3840.0 + 1500.0, 500.0)
        );
    }
}
