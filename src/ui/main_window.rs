use std::{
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
    capture::source::find_window_by_title,
    config::{CaptureMode, Config},
    database::Database,
    market::MarketHandle,
    theme::Theme,
    ui::{
        inventory::InventoryApp,
        market::MarketApp,
        overlay::{OverlayState, Reward, draw_overlay, draw_reward_list, refresh_ownership},
        settings::SettingsApp,
        snapit::{SnapCapture, SnapItApp, draw_tile_labels, overlay_bounds, tile_labels},
        state::{
            DetectionState, InventoryState, LastCaptureState, MainUiState, WindowCaptureState,
            WindowTitleState,
        },
    },
};

pub struct MainApp {
    overlay_state: OverlayState,
    last_capture_state: LastCaptureState,
    reward_receiver: mpsc::Receiver<(Vec<Reward>, Theme, Vec<String>)>,
    ui_state: MainUiState,
    window_title_state: WindowTitleState,
    window_capture_state: WindowCaptureState,
    window_title_input: String,
    capture_mode: CaptureMode,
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
    last_window_check: std::time::Instant,
}

/// A transparent, click-through window that stays above the game.
///
/// "Always on top" is not enough: window managers such as KWin stack an active fullscreen
/// window above it, so the overlay disappears as soon as the game is clicked. On X11 (which
/// includes XWayland) the window is therefore override-redirect: the window manager leaves it
/// alone, keeps it above all managed windows and uses its exact position. Native Wayland
/// ignores both settings.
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

impl MainApp {
    pub fn new(
        reward_receiver: mpsc::Receiver<(Vec<Reward>, Theme, Vec<String>)>,
        detection: DetectionState,
        window_title_state: WindowTitleState,
        window_capture_state: WindowCaptureState,
        config: &Config,
        database: Arc<Database>,
        inventory: InventoryState,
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
            ui_state: MainUiState::new(detection),
            window_title_state,
            window_capture_state,
            window_title_input,
            capture_mode,
            overlay_enabled: true,
            overlay_active: false,
            settings_open: Arc::new(AtomicBool::new(false)),
            settings_app: Arc::new(Mutex::new(SettingsApp::new())),
            inventory_app: Arc::new(Mutex::new(InventoryApp::new(
                database.clone(),
                inventory.clone(),
                market.clone(),
            ))),
            market_open: Arc::new(AtomicBool::new(false)),
            market_app: Arc::new(Mutex::new(MarketApp::new(market))),
            ownership_revision: inventory.revision(),
            snapit_receiver: None,
            snapit_open: Arc::new(AtomicBool::new(false)),
            snapit_app: Arc::new(Mutex::new(SnapItApp::new(
                database.clone(),
                inventory.clone(),
            ))),
            snapit_overlay_since: None,
            database,
            inventory,
            inventory_open: Arc::new(AtomicBool::new(false)),
            last_window_check: std::time::Instant::now(),
        }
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
}

impl eframe::App for MainApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let check_interval = Duration::from_secs(3);
        let elapsed = self.last_window_check.elapsed();
        if self.capture_mode == CaptureMode::Window {
            if elapsed >= check_interval {
                let current_title = self.window_title_state.get();
                find_window_by_title(&current_title, &self.window_capture_state);
                self.last_window_check = std::time::Instant::now();
                ctx.request_repaint_after(check_interval);
            } else {
                ctx.request_repaint_after(check_interval - elapsed);
            }
        }

        self.sync_ownership();
        self.receive_snapit(ctx);

        if let Some(since) = self.snapit_overlay_since {
            if since.elapsed() >= SNAPIT_OVERLAY_TIMEOUT {
                self.snapit_overlay_since = None;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(SNAPIT_OVERLAY_TIMEOUT - since.elapsed());
            }
        }

        let did_update = if let Ok((mut rewards, _, _)) = self.reward_receiver.try_recv() {
            refresh_ownership(&mut rewards, &self.database, &self.inventory);
            self.last_capture_state.update(rewards.clone());
            self.overlay_state.set_rewards(rewards);
            true
        } else {
            false
        };

        if did_update {
            self.overlay_active = self.overlay_enabled;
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
            let timeout = Duration::from_secs(10);
            if last_update.elapsed() >= timeout {
                self.overlay_state.rewards.clear();
                self.overlay_active = false;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(timeout - last_update.elapsed());
            }
        }
    }

    /// Transparent, so the overlay windows show the game behind them. The main window paints
    /// its own background in [`Self::ui`].
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, ui.visuals().panel_fill);

        // The inventory may have changed in the inventory window since `logic` ran.
        self.sync_ownership();

        egui::Frame::central_panel(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("WFinfo-rs");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Settings").clicked() {
                        self.ui_state.open_settings();
                        self.settings_open.store(true, Ordering::SeqCst);
                    }
                    if ui
                        .button("Market")
                        .on_hover_text("Your warframe.market orders")
                        .clicked()
                    {
                        self.market_open.store(true, Ordering::SeqCst);
                    }
                    if ui.button("Inventory").clicked() {
                        self.inventory_open.store(true, Ordering::SeqCst);
                    }
                    if ui
                        .button("Snap-it")
                        .on_hover_text("Results of the last inventory scan")
                        .clicked()
                    {
                        self.snapit_open.store(true, Ordering::SeqCst);
                    }
                });
            });

            ui.horizontal(|ui| {
                ui.label("Status:");
                ui.strong(self.ui_state.detection.status_label());
                ui.separator();
                ui.label("Capture:");
                ui.strong(self.window_capture_state.status_label());
                ui.separator();
                if ui
                    .checkbox(&mut self.overlay_enabled, "Overlay enabled")
                    .changed()
                    && !self.overlay_enabled
                {
                    self.overlay_active = false;
                    self.overlay_state.rewards.clear();
                    ui.ctx().request_repaint();
                }
            });

            ui.separator();

            ui.horizontal(|ui| {
                ui.label("Window:");
                let response = ui.text_edit_singleline(&mut self.window_title_input);
                if response.changed() && self.capture_mode == CaptureMode::Window {
                    debug!("Window title changed to {}", self.window_title_input);
                    let new_title = self.window_title_input.trim().to_string();
                    self.window_title_state.set(new_title.clone());
                    self.window_capture_state.set_not_found(new_title);
                } else if response.changed() {
                    let new_title = self.window_title_input.trim().to_string();
                    self.window_title_state.set(new_title);
                }

                if self.capture_mode == CaptureMode::Window && ui.button("Refresh").clicked() {
                    let current_title = self.window_title_state.get();
                    find_window_by_title(&current_title, &self.window_capture_state);
                } else if self.capture_mode == CaptureMode::Monitor
                    && ui.button("Refresh").clicked()
                {
                    self.window_capture_state
                        .set_found("Primary Monitor".to_string());
                }
            });

            if let Some(error) = &self.ui_state.last_error {
                ui.colored_label(egui::Color32::RED, error);
            }
            if let Some(error) = self.inventory.last_error() {
                ui.colored_label(egui::Color32::RED, error);
            }

            ui.separator();

            egui::CollapsingHeader::new("Last capture result")
                .default_open(true)
                .show(ui, |ui| match self.last_capture_state.rewards() {
                    Some([]) => {
                        ui.label("The last capture did not contain any rewards.");
                    }
                    Some(rewards) => draw_reward_list(ui, rewards, Some(&self.inventory)),
                    None => {
                        ui.label("No capture result yet.");
                    }
                });

            if self.settings_open.load(Ordering::SeqCst) {
                let settings_open = self.settings_open.clone();
                let settings_app = self.settings_app.clone();
                let settings_builder = egui::ViewportBuilder::default()
                    .with_title("WFinfo-rs Settings")
                    .with_inner_size([800.0, 500.0]);

                ui.ctx().show_viewport_deferred(
                    egui::ViewportId::from_hash_of("wfinfo-settings"),
                    settings_builder,
                    move |viewport_ui, _class| {
                        if viewport_ui
                            .ctx()
                            .input(|input| input.viewport().close_requested())
                        {
                            settings_open.store(false, Ordering::SeqCst);
                            viewport_ui.ctx().request_repaint();
                            return;
                        }

                        egui::CentralPanel::default().show(viewport_ui, |ui| {
                            match settings_app.lock() {
                                Ok(mut settings_app) => settings_app.ui(ui),
                                Err(_) => {
                                    ui.colored_label(
                                        egui::Color32::RED,
                                        "Settings UI state is unavailable",
                                    );
                                }
                            }
                        });
                    },
                );
            }

            if self.inventory_open.load(Ordering::SeqCst) {
                let inventory_open = self.inventory_open.clone();
                let inventory_app = self.inventory_app.clone();
                let inventory_builder = egui::ViewportBuilder::default()
                    .with_title("WFinfo-rs Inventory")
                    .with_inner_size([1120.0, 720.0]);

                ui.ctx().show_viewport_deferred(
                    egui::ViewportId::from_hash_of("wfinfo-inventory"),
                    inventory_builder,
                    move |viewport_ui, _class| {
                        if viewport_ui
                            .ctx()
                            .input(|input| input.viewport().close_requested())
                        {
                            inventory_open.store(false, Ordering::SeqCst);
                            viewport_ui.ctx().request_repaint();
                            return;
                        }

                        egui::CentralPanel::default().show(viewport_ui, |ui| {
                            match inventory_app.lock() {
                                Ok(mut inventory_app) => inventory_app.ui(ui),
                                Err(_) => {
                                    ui.colored_label(
                                        egui::Color32::RED,
                                        "Inventory UI state is unavailable",
                                    );
                                }
                            }
                        });
                    },
                );
            }

            if self.market_open.load(Ordering::SeqCst) {
                let market_open = self.market_open.clone();
                let market_app = self.market_app.clone();
                let market_builder = egui::ViewportBuilder::default()
                    .with_title("WFinfo-rs Market")
                    .with_inner_size([820.0, 560.0]);

                ui.ctx().show_viewport_deferred(
                    egui::ViewportId::from_hash_of("wfinfo-market"),
                    market_builder,
                    move |viewport_ui, _class| {
                        if viewport_ui
                            .ctx()
                            .input(|input| input.viewport().close_requested())
                        {
                            market_open.store(false, Ordering::SeqCst);
                            viewport_ui.ctx().request_repaint();
                            return;
                        }

                        egui::CentralPanel::default().show(viewport_ui, |ui| {
                            match market_app.lock() {
                                Ok(mut market_app) => market_app.ui(ui),
                                Err(_) => {
                                    ui.colored_label(
                                        egui::Color32::RED,
                                        "Market UI state is unavailable",
                                    );
                                }
                            }
                        });
                    },
                );
            }

            if self.snapit_open.load(Ordering::SeqCst) {
                let snapit_open = self.snapit_open.clone();
                let snapit_app = self.snapit_app.clone();
                let snapit_builder = egui::ViewportBuilder::default()
                    .with_title("WFinfo-rs Snap-it")
                    .with_inner_size([760.0, 520.0]);

                ui.ctx().show_viewport_deferred(
                    egui::ViewportId::from_hash_of("wfinfo-snapit"),
                    snapit_builder,
                    move |viewport_ui, _class| {
                        if viewport_ui
                            .ctx()
                            .input(|input| input.viewport().close_requested())
                        {
                            snapit_open.store(false, Ordering::SeqCst);
                            viewport_ui.ctx().request_repaint();
                            return;
                        }

                        egui::CentralPanel::default().show(viewport_ui, |ui| {
                            match snapit_app.lock() {
                                Ok(mut snapit_app) => snapit_app.ui(ui),
                                Err(_) => {
                                    ui.colored_label(
                                        egui::Color32::RED,
                                        "Snap-it UI state is unavailable",
                                    );
                                }
                            }
                        });
                    },
                );
            }

            if self.overlay_enabled
                && self.snapit_overlay_since.is_some()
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

                ui.ctx().show_viewport_deferred(
                    egui::ViewportId::from_hash_of("wfinfo-snapit-overlay"),
                    labels_builder,
                    move |viewport_ui, _class| {
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(viewport_ui, |ui| draw_tile_labels(ui, &labels));
                    },
                );
            }

            if self.overlay_enabled && self.overlay_active {
                let overlay_snapshot = self.overlay_state.clone();
                let overlay_builder = overlay_viewport("WFinfo-rs Overlay");

                ui.ctx().show_viewport_deferred(
                    egui::ViewportId::from_hash_of("wfinfo-overlay"),
                    overlay_builder,
                    move |viewport_ui, _class| {
                        egui::CentralPanel::default().show(viewport_ui, |ui| {
                            draw_overlay(ui, &overlay_snapshot);
                        });
                    },
                );
            }
        });
    }
}
