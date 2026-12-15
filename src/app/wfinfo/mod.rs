use std::{
    panic::{self, AssertUnwindSafe},
    sync::{Arc, mpsc},
    thread::{self, sleep},
    time::{Duration, Instant},
};

mod detection;
mod triggers;

use detection::{Detection, run_detection};
use triggers::{CaptureTrigger, RewardScreenState, click_watcher, hotkey_watcher, log_watcher};

/// Extra captures when an automatic capture finds no rewards while the screen is still open.
const MAX_RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(1000);

/// Whether to capture again after a capture that found `rewards_found` rewards.
///
/// Only automatic captures are retried, only while the reward screen is still open, and at most
/// [`MAX_RETRIES`] times. Manual captures run exactly once.
fn should_retry(
    trigger: CaptureTrigger,
    rewards_found: bool,
    screen_open: bool,
    retries_done: u32,
) -> bool {
    trigger == CaptureTrigger::Automatic
        && !rewards_found
        && screen_open
        && retries_done < MAX_RETRIES
}

use crate::{
    capture::{
        labels::{save_screenshot_and_label, save_snapit_screenshot},
        monitors::{XMonitor, image_to_screen, x_monitors},
        source::{capture_image_with_origin, find_window_by_title},
    },
    config::{Args, CaptureMode, Config},
    database::{Database, cache::ensure_database_files},
    inventory::{Inventory, inventory_path},
    ocr::{init_ocr, reward_card_anchors, shutdown_ocr},
    snapit::snap,
    ui::{
        auto_add::{AutoAddState, RewardScreen},
        main_window::MainApp,
        overlay::{Reward, RewardPlacement, RewardScan, ShownRewards, refresh_ownership},
        snapit::SnapCapture,
        state::{
            InventoryState, ScanKind, ScanOutcome, ScanStatus, WindowCaptureState, WindowTitleState,
        },
    },
};
use env_logger::{Builder, Env};
use log::{debug, error, info, warn};

/// Runs the main app with the parsed command-line arguments.
///
/// # Errors
///
/// Returns an error if the configuration is invalid, the item database cannot be loaded or the
/// window cannot be created.
pub fn run(args: &Args) -> anyhow::Result<()> {
    // Load configuration from file
    let config_path = Config::resolve_file_path(args.config_file.as_deref())?;

    let mut config = Config::load_from_file(&config_path).unwrap_or_else(|err| {
        eprintln!("Error loading config file: {err}");
        eprintln!("Using default configuration");
        Config::default()
    });

    // Update configuration with command-line arguments
    config.update_from_args(args);

    // Validate configuration
    if let Err(err) = config.validate() {
        eprintln!("Configuration error: {err}");
        return Err(err);
    }

    // Set up logging
    let env = Env::default()
        .filter_or("WFINFO_RS_LOG", &config.log_level)
        .write_style_or("WFINFO_RS_STYLE", "always");
    let mut builder = Builder::new();
    // libwayshot-xcap (Wayland capture in xcap) logs "Ignoring a wl_output with version < 4" as
    // an error for every Wayland global that is not an output, on every capture. It is noise,
    // so the module is off unless WFINFO_RS_LOG names it (e.g. `WFINFO_RS_LOG=info,libwayshot_xcap=debug`).
    // The environment is parsed after this, so its directives win.
    builder.filter_module("libwayshot_xcap", log::LevelFilter::Off);
    builder.parse_env(env);

    if config.log_timestamps {
        builder.format_timestamp_secs();
    } else {
        builder.format_timestamp(None);
    }

    builder
        .format_level(false)
        .format_module_path(false)
        .format_target(false)
        .init();

    let window_capture_state = WindowCaptureState::new(config.window_name.clone());

    if config.capture_mode == CaptureMode::Window {
        if let Some(warframe_window) =
            find_window_by_title(&config.window_name, &window_capture_state)
        {
            debug!(
                "Capture source resolution: {:?}x{:?}",
                warframe_window.width().unwrap_or(0),
                warframe_window.height().unwrap_or(0)
            );
        } else {
            warn!(
                "Warframe window with title '{}' not found. Update the title in the main UI to continue.",
                config.window_name
            );
        }
    } else {
        window_capture_state.set_found("Primary Monitor".to_string());
    }

    info!("Ensuring database files are available");
    let (prices_path, items_path) = ensure_database_files(&config)?;

    let db = Arc::new(Database::load_from_file(&prices_path, &items_path)?);

    info!("Loaded database");

    let inventory = load_inventory(&config);

    if let Err(err) = init_ocr() {
        error!("{err}. Reward detection will not work until this is fixed.");
    }

    let (event_sender, event_receiver) = mpsc::channel();
    let (reward_sender, reward_receiver) = mpsc::channel::<RewardScan>();
    let scan_status = ScanStatus::new();
    let screen_state = RewardScreenState::default();
    let auto_add = AutoAddState::new(config.auto_add, click_watcher);

    if let Some(log_path) = &config.game_log_file_path {
        log_watcher(
            log_path.clone(),
            event_sender.clone(),
            config.capture_delay_ms,
            screen_state.clone(),
            scan_status.clone(),
            auto_add.clone(),
        );
    } else {
        warn!("No game log file path specified, automatic detection disabled");
    }

    // Created here, on the thread that runs the event loop below, which delivers the presses
    // on Windows. Kept until the loop ends.
    let _hotkeys = hotkey_watcher(
        vec![
            (config.hotkey.parse()?, CaptureTrigger::Manual),
            (config.snapit_hotkey.parse()?, CaptureTrigger::SnapIt),
        ],
        event_sender,
    );
    let (snapit_sender, snapit_receiver) = mpsc::channel::<SnapCapture>();

    let window_title_state = WindowTitleState::new(config.window_name.clone());

    // Started before the event loop: the UI backend depends on whether it works.
    let overlay_sink = layer_overlay_sink(&scan_status);

    let options = eframe::NativeOptions {
        // Overlays are transparent. egui-wgpu only gives a window a surface with alpha when the
        // root window is transparent; the main window paints its own background.
        viewport: eframe::egui::ViewportBuilder::default().with_transparent(true),
        event_loop_builder: x11_event_loop_hook(overlay_sink.is_some()),
        ..Default::default()
    };
    let scan_status_ui = scan_status.clone();
    let window_title_ui = window_title_state.clone();
    let window_capture_ui = window_capture_state.clone();

    let config_clone = config.clone();
    eframe::run_native(
        "WFinfo-rs",
        options,
        Box::new(move |cc| {
            crate::ui::theme::install(&cc.egui_ctx);
            scan_status.attach(cc.egui_ctx.clone());
            auto_add.attach(cc.egui_ctx.clone());
            let scan_status_thread = scan_status.clone();
            let worker = ScanWorker {
                config: config_clone.clone(),
                window_title: window_title_state.clone(),
                window_capture: window_capture_state.clone(),
                database: Arc::clone(&db),
                screen_state,
                reward_sender,
                auto_add: auto_add.clone(),
                overlay_sink: overlay_sink.clone(),
                inventory: inventory.clone(),
            };

            thread::spawn(move || {
                while let Ok(trigger) = event_receiver.recv() {
                    let kind = match trigger {
                        CaptureTrigger::Automatic => ScanKind::Reward,
                        CaptureTrigger::Manual => ScanKind::Manual,
                        CaptureTrigger::SnapIt => ScanKind::SnapIt,
                    };
                    scan_status_thread.scanning(kind, Instant::now());

                    // A panic in a scan must not leave the status at "scanning" or end this
                    // thread: later scans still run.
                    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                        if trigger == CaptureTrigger::SnapIt {
                            run_snapit(
                                &worker.config,
                                &worker.window_title.get(),
                                &worker.window_capture,
                                &worker.database,
                                &snapit_sender,
                            )
                        } else {
                            worker.scan_rewards(trigger, kind)
                        }
                    }))
                    .unwrap_or_else(|payload| {
                        let message = payload
                            .downcast_ref::<&str>()
                            .map(ToString::to_string)
                            .or_else(|| payload.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "unknown panic".to_string());
                        error!("Scan crashed: {message}");
                        ScanOutcome::Failed("The scan crashed, see the log".to_string())
                    });

                    scan_status_thread.finished(outcome, Instant::now());
                }
            });

            let app = MainApp::new(
                reward_receiver,
                scan_status_ui,
                window_title_ui,
                window_capture_ui,
                &config_clone,
                db,
                inventory,
                auto_add,
                config_path,
            )
            .with_snapit_receiver(snapit_receiver);
            Ok(Box::new(match overlay_sink {
                Some(sink) => app.with_overlay_sink(sink),
                None => app,
            }))
        }),
    )?;

    // Clean up OCR resources
    shutdown_ocr();
    Ok(())
}

/// How the overlays over the game are drawn, from `WFINFO_RS_OVERLAY`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayBackend {
    /// A Wayland layer surface when the compositor offers one, X11 windows otherwise.
    Auto,
    /// A Wayland layer surface (`zwlr_layer_shell_v1`); X11 windows if there is none.
    LayerShell,
    /// Override-redirect X11 windows, also under XWayland.
    X11,
}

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
        reason = "only the layer-shell overlay and the tests use it"
    )
)]
fn overlay_backend(value: Option<&str>) -> OverlayBackend {
    match value.map(str::to_ascii_lowercase).as_deref() {
        Some("layer-shell" | "layer_shell" | "layershell" | "wayland") => {
            OverlayBackend::LayerShell
        }
        Some("x11") => OverlayBackend::X11,
        _ => OverlayBackend::Auto,
    }
}

/// The layer-shell overlay, unless `WFINFO_RS_OVERLAY=x11` or the compositor cannot show one.
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn layer_overlay_sink(status: &ScanStatus) -> Option<Arc<dyn crate::ui::overlay::OverlaySink>> {
    let backend = overlay_backend(std::env::var("WFINFO_RS_OVERLAY").ok().as_deref());
    if backend == OverlayBackend::X11 {
        info!("Overlays: X11 windows (WFINFO_RS_OVERLAY=x11)");
        return None;
    }
    match crate::ui::layer_overlay::LayerOverlay::spawn(status) {
        Ok(overlay) => Some(Arc::new(overlay)),
        Err(error) => {
            if backend == OverlayBackend::LayerShell {
                warn!("Layer-shell overlay unavailable, using X11 windows: {error:#}");
            } else {
                info!("Overlays: X11 windows ({error:#})");
            }
            None
        }
    }
}

/// Layer surfaces exist only on Wayland; elsewhere the overlays are egui viewports.
#[cfg(not(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
fn layer_overlay_sink(_status: &ScanStatus) -> Option<Arc<dyn crate::ui::overlay::OverlaySink>> {
    None
}

/// Whether the UI should run on X11, which under Wayland means XWayland.
///
/// Wayland lets no window stay on top of others or choose its position, so overlay windows
/// would be hidden behind the game and Snap-it labels would not line up with the tiles. When
/// the overlays are on a layer surface (see `layer_overlay_sink`) that does not matter, and the
/// UI runs natively; otherwise it runs under XWayland when an X server is available. The global
/// hotkeys and the click listener open their own X connections, so they work either way.
/// `WFINFO_RS_BACKEND=wayland` or `x11` overrides the choice.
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
        reason = "only the X11 event-loop hook and the tests use it"
    )
)]
fn prefer_x11_backend(has_x_display: bool, backend: Option<&str>, layer_overlay: bool) -> bool {
    match backend.map(str::to_ascii_lowercase).as_deref() {
        Some("wayland") => false,
        Some("x11") => has_x_display,
        _ => has_x_display && !layer_overlay,
    }
}

/// The event-loop hook that selects winit's X11 backend, when it should (see `prefer_x11_backend`).
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn x11_event_loop_hook(layer_overlay: bool) -> Option<eframe::EventLoopBuilderHook> {
    let use_x11 = prefer_x11_backend(
        std::env::var_os("DISPLAY").is_some(),
        std::env::var("WFINFO_RS_BACKEND").ok().as_deref(),
        layer_overlay,
    );
    let backend = if use_x11 {
        "X11"
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        "Wayland"
    } else {
        "default"
    };
    info!("UI backend: {backend}");
    use_x11.then(|| -> eframe::EventLoopBuilderHook {
        Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        })
    })
}

/// X11 exists only on Linux and the BSDs; elsewhere the UI uses winit's default backend.
#[cfg(not(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
fn x11_event_loop_hook(_layer_overlay: bool) -> Option<eframe::EventLoopBuilderHook> {
    None
}

/// What the scan thread needs to capture and recognise a reward screen.
struct ScanWorker {
    config: Config,
    window_title: WindowTitleState,
    window_capture: WindowCaptureState,
    database: Arc<Database>,
    screen_state: RewardScreenState,
    reward_sender: mpsc::Sender<RewardScan>,
    auto_add: AutoAddState,
    /// Gets the rewards at once, as the main window may only see them late while it is hidden.
    overlay_sink: Option<Arc<dyn crate::ui::overlay::OverlaySink>>,
    inventory: InventoryState,
}

impl ScanWorker {
    /// Captures the reward screen and recognises its rewards, retrying an automatic capture that
    /// finds none while the screen is still open.
    fn scan_rewards(&self, trigger: CaptureTrigger, kind: ScanKind) -> ScanOutcome {
        let Self {
            config,
            window_title,
            window_capture,
            database,
            screen_state,
            reward_sender,
            auto_add,
            overlay_sink,
            inventory,
        } = self;
        let outcome;

        let mut retries_done = 0;
        loop {
            info!("Capturing from trigger: {trigger:?} kind: {kind:?}");
            let current_title = window_title.get();
            let (image, origin) = match capture_image_with_origin(
                &config.capture_mode,
                &current_title,
                window_capture,
            ) {
                Ok(capture) => capture,
                Err(err) => {
                    // Not finding the window will not fix itself within a retry.
                    error!("{err}");
                    outcome = ScanOutcome::Failed(err);
                    break;
                }
            };

            let result = run_detection(&image, database);
            let rewards_found = matches!(&result, Ok(detection) if !detection.rewards.is_empty());
            if should_retry(trigger, rewards_found, screen_state.is_open(), retries_done) {
                retries_done += 1;
                info!(
                    "No rewards found, retrying in {} ms ({retries_done}/{MAX_RETRIES})",
                    RETRY_DELAY.as_millis()
                );
                sleep(RETRY_DELAY);
                continue;
            }

            match result {
                Ok(Detection {
                    rewards,
                    theme,
                    raw_text,
                    ui_scaling,
                }) => {
                    outcome = if rewards.is_empty() {
                        ScanOutcome::Empty
                    } else {
                        ScanOutcome::Found(rewards.len())
                    };
                    if config.save_screenshots
                        && let Err(e) = save_screenshot_and_label(&image, &theme, &raw_text)
                    {
                        error!("Failed to save screenshot: {e}");
                    }
                    let screen = RewardScreen {
                        origin,
                        width: image.width(),
                        height: image.height(),
                        // One OCR text per card, recognised or not.
                        slot_count: raw_text.len(),
                    };
                    let at = Instant::now();
                    let placement = reward_placement(
                        &rewards,
                        &screen,
                        ui_scaling,
                        captured_monitor(&config.capture_mode).as_ref(),
                    );
                    auto_add.record(rewards.clone(), screen, at);
                    if let Some(sink) = overlay_sink {
                        let mut shown = rewards.clone();
                        refresh_ownership(&mut shown, database, inventory);
                        sink.show_rewards(ShownRewards {
                            rewards: shown,
                            placement: placement.clone(),
                            at,
                        });
                    }
                    let scan = RewardScan {
                        rewards,
                        at,
                        placement,
                    };
                    if let Err(e) = reward_sender.send(scan) {
                        error!("Failed to send rewards to UI: {e}");
                    }
                }
                Err(e) => {
                    error!("Error during detection: {e}");
                    outcome = ScanOutcome::Failed(e.to_string());
                }
            }
            break;
        }

        outcome
    }
}

/// The monitor a capture in `mode` shows, when it is one: monitor capture takes the first.
fn captured_monitor(mode: &CaptureMode) -> Option<XMonitor> {
    if *mode != CaptureMode::Monitor {
        return None;
    }
    x_monitors()
        .inspect_err(|error| debug!("Cannot list the monitors: {error:#}"))
        .ok()?
        .into_iter()
        .next()
}

/// Where the cards of `rewards` go on the screen: below their names on the captured `screen`,
/// drawn at in-game UI scale `ui_scaling`. `monitor` is the captured monitor in monitor capture
/// mode (see [`image_to_screen`]).
fn reward_placement(
    rewards: &[Reward],
    screen: &RewardScreen,
    ui_scaling: f32,
    monitor: Option<&XMonitor>,
) -> RewardPlacement {
    let anchors = reward_card_anchors(screen.width, screen.height, screen.slot_count, ui_scaling);
    let to_screen = image_to_screen(screen.origin, (screen.width, screen.height), monitor);
    RewardPlacement {
        anchors: rewards
            .iter()
            .map(|reward| {
                let (x, y) = to_screen(anchors.get(reward.slot).copied().unwrap_or_default());
                eframe::egui::pos2(x, y)
            })
            .collect(),
        scale: screen.origin.scale.max(0.1),
    }
}

/// Captures the inventory screen, runs Snap-it and sends the result to the UI.
fn run_snapit(
    config: &Config,
    window_title: &str,
    window_capture: &WindowCaptureState,
    database: &Database,
    sender: &mpsc::Sender<SnapCapture>,
) -> ScanOutcome {
    info!("Snap-it: capturing");
    let (image, origin) =
        match capture_image_with_origin(&config.capture_mode, window_title, window_capture) {
            Ok(capture) => capture,
            Err(err) => {
                error!("{err}");
                return ScanOutcome::Failed(err);
            }
        };
    let result = match snap(&image, database) {
        Ok(result) => result,
        Err(err) => {
            error!("Snap-it failed: {err}");
            return ScanOutcome::Failed(err.to_string());
        }
    };
    let outcome = if result.items.is_empty() {
        ScanOutcome::Empty
    } else {
        ScanOutcome::Found(result.items.len())
    };
    info!("Snap-it: {} parts recognized", result.items.len());
    for item in &result.items {
        info!(
            "\t{} x{}\t{}p\t{}d",
            item.item_name, item.count, item.platinum, item.ducats
        );
    }
    if config.save_screenshots
        && let Err(err) = save_snapit_screenshot(&image, &result)
    {
        error!("Failed to save Snap-it screenshot: {err}");
    }
    if let Err(err) = sender.send(SnapCapture { result, origin }) {
        error!("Failed to send Snap-it result to UI: {err}");
    }
    outcome
}

/// Loads the inventory. If it cannot be read, the app keeps running with an inventory that
/// is not saved, so the existing file is never overwritten.
fn load_inventory(config: &Config) -> InventoryState {
    let path = match inventory_path(config) {
        Ok(path) => path,
        Err(err) => {
            error!("{err:#}");
            let state = InventoryState::in_memory(Inventory::default());
            state.set_error(format!("Inventory is not saved: {err:#}"));
            return state;
        }
    };

    match Inventory::load(&path) {
        Ok(inventory) => {
            info!("Loaded inventory from {}", path.display());
            InventoryState::new(inventory, path)
        }
        Err(err) => {
            error!("Failed to load inventory: {err:#}");
            let state = InventoryState::in_memory(Inventory::default());
            state.set_error(format!(
                "Failed to load inventory, changes are not saved: {err:#}"
            ));
            state
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn overlay_backend_is_read_from_the_environment() {
        assert_eq!(overlay_backend(None), OverlayBackend::Auto);
        assert_eq!(overlay_backend(Some("auto")), OverlayBackend::Auto);
        assert_eq!(
            overlay_backend(Some("layer-shell")),
            OverlayBackend::LayerShell
        );
        assert_eq!(overlay_backend(Some("Wayland")), OverlayBackend::LayerShell);
        assert_eq!(overlay_backend(Some("X11")), OverlayBackend::X11);
        assert_eq!(overlay_backend(Some("nonsense")), OverlayBackend::Auto);
    }

    #[test]
    fn x11_backend_is_preferred_when_available() {
        assert!(prefer_x11_backend(true, None, false));
        assert!(prefer_x11_backend(true, Some("x11"), false));
        assert!(!prefer_x11_backend(true, Some("wayland"), false));
        assert!(!prefer_x11_backend(true, Some("Wayland"), false));
        assert!(!prefer_x11_backend(false, None, false));
    }

    #[test]
    fn ui_runs_natively_when_the_overlays_are_on_a_layer_surface() {
        assert!(!prefer_x11_backend(true, None, true));
        assert!(prefer_x11_backend(true, Some("X11"), true));
        assert!(!prefer_x11_backend(false, Some("x11"), true));
    }

    #[test]
    fn retries_automatic_capture_without_rewards_while_screen_is_open() {
        assert!(should_retry(CaptureTrigger::Automatic, false, true, 0));
        assert!(should_retry(
            CaptureTrigger::Automatic,
            false,
            true,
            MAX_RETRIES - 1
        ));
    }

    #[test]
    fn does_not_retry_otherwise() {
        // Rewards were found.
        assert!(!should_retry(CaptureTrigger::Automatic, true, true, 0));
        // The screen closed.
        assert!(!should_retry(CaptureTrigger::Automatic, false, false, 0));
        // Out of retries.
        assert!(!should_retry(
            CaptureTrigger::Automatic,
            false,
            true,
            MAX_RETRIES
        ));
        // Manual captures run once.
        assert!(!should_retry(CaptureTrigger::Manual, false, true, 0));
    }
}

#[cfg(test)]
mod test {
    use crate::capture::labels::Label;
    use crate::database::Item;
    use crate::ocr::extract_parts;
    use crate::ocr::{detect_theme, get_tessdata_path};
    use image::ImageReader;
    use indexmap::IndexMap;
    use rayon::prelude::*;
    use std::collections::BTreeMap;
    use std::fs::read_to_string;
    use xberg_tesseract::TesseractAPI as Tesseract;

    use super::*;
    use anyhow::Context;

    use crate::ocr::{normalize_string, reward_image_to_reward_names};

    /// Opens and decodes an image from `test-images/`.
    ///
    /// The images are stored in Git LFS. Without LFS, the files are small text pointers,
    /// which would otherwise fail with an unhelpful "Invalid PNG signature" error.
    fn open_test_image(path: &str) -> anyhow::Result<image::DynamicImage> {
        if std::fs::read(path).is_ok_and(|bytes| bytes.starts_with(b"version https://git-lfs")) {
            panic!(
                "{path} is a Git LFS pointer, not an image. Run `git lfs install && git lfs pull`."
            );
        }
        ImageReader::open(path)
            .with_context(|| format!("Failed to open image {path}"))?
            .decode()
            .with_context(|| format!("Failed to decode image {path}"))
    }

    #[test]
    fn reward_card_anchors_fit_the_screenshots() -> anyhow::Result<()> {
        use crate::ocr::{detect_theme, extract_parts, reward_card_anchors, reward_ui_scaling};
        for name in [
            "FullScreenShot2026-02-25 22-36-26255760907.png",
            "FullScreenShot2026-02-25 22-49-36599898510.png",
        ] {
            let image = open_test_image(&format!("test-images/{name}"))?;
            let theme = detect_theme(&image)?;
            let ui_scaling = reward_ui_scaling(&image, &theme);
            let slots = extract_parts(&image, &theme).len();
            let anchors = reward_card_anchors(image.width(), image.height(), slots, ui_scaling);
            assert!(
                (0.5..1.0).contains(&ui_scaling),
                "{name}: UI scale {ui_scaling}"
            );
            assert_eq!(anchors.len(), slots);
            // The screenshots are 4K at about 97 % UI scale: the anchors sit centred under the
            // four cards (checked by eye), below the names at y ≈ 900 and the players who
            // picked them, whose four rows would end at y ≈ 1225.
            for ((x, y), expected_x) in anchors.iter().zip([1216.0, 1685.0, 2155.0, 2624.0]) {
                assert!((x - expected_x).abs() < 20.0, "{name}: card at x {x}");
                assert!((1230.0..1280.0).contains(y), "{name}: card at y {y}");
            }
        }
        Ok(())
    }

    #[test]
    fn single_image() -> anyhow::Result<()> {
        let image = open_test_image("test-images/FullScreenShot2026-02-25 22-36-26255760907.png")?;

        let (text, _theme) = reward_image_to_reward_names(&image, None)?;
        let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
        println!("{text:#?}");

        let db = Database::load_test_data()?;
        let items: Vec<_> = text.iter().map(|s| db.find_item(s, None)).collect();
        println!("{items:#?}");

        assert_eq!(
            items[0].context("Didn't find item 0")?.drop_name,
            "Daikyu Prime Blueprint"
        );
        assert_eq!(
            items[1].context("Didn't find item 1")?.drop_name,
            "Forma Blueprint"
        );
        assert_eq!(
            items[2].context("Didn't find item 2")?.drop_name,
            "Forma Blueprint"
        );
        assert_eq!(
            items[3].context("Didn't find item 3")?.drop_name,
            "Sevagoth Prime Blueprint"
        );

        Ok(())
    }

    #[test]
    fn wfi_images_exact() -> anyhow::Result<()> {
        let labels: IndexMap<String, Label> = serde_json::from_str(
            &read_to_string("test-images/labels.json").context("Failed to read labels file")?,
        )?;

        for (filename, label) in labels {
            let image = open_test_image(&format!("test-images/{filename}"))?;

            let (text, _theme) = reward_image_to_reward_names(&image, None)?;
            let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
            println!("{text:#?}");

            let db = Database::load_test_data()?;
            let items: Vec<Option<&Item>> = text.iter().map(|s| db.find_item(s, None)).collect();
            println!("{items:#?}");
            println!("{filename}");

            let item_names = items
                .iter()
                .map(|item| item.map(|item| item.drop_name.clone()));

            let expected_item_names = label.items.iter().map(|s| {
                let normalized = normalize_string(s);
                if normalized.is_empty() {
                    None
                } else {
                    db.find_item(&normalized, None)
                        .map(|item| item.drop_name.clone())
                }
            });

            for (result, expectation) in item_names.zip(expected_item_names) {
                assert_eq!(result, expectation);
            }
        }

        Ok(())
    }

    #[test]
    fn wfi_images_99_percent() -> anyhow::Result<()> {
        // Skip this dataset-heavy test when images are not present in the repo
        let has_images = std::fs::read_dir("test-images")
            .ok()
            .is_some_and(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .any(|p| matches!(p.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase), Some(ext) if ext == "png" || ext == "jpg" || ext == "jpeg"))
            });
        if !has_images {
            eprintln!("Skipping wfi_images_99_percent: no images found in 'test-images/'");
            return Ok(());
        }

        let labels: BTreeMap<String, Label> = serde_json::from_str(
            &read_to_string("test-images/labels.json").context("Failed to read labels file")?,
        )?;

        let total = labels.len();
        let success_count: usize = labels
            .into_par_iter()
            .map(|(filename, label)| -> anyhow::Result<usize> {
                let image = open_test_image(&format!("test-images/{filename}"))?;

                let (text, _theme) = match reward_image_to_reward_names(&image, None) {
                    Ok(res) => res,
                    Err(e) => {
                        println!("Error processing image {filename}: {e}");
                        return Ok(0);
                    }
                };

                let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
                println!("{text:#?}");

                let db = match Database::load_test_data() {
                    Ok(db) => db,
                    Err(e) => {
                        println!("Error loading database for image {filename}: {e}");
                        return Ok(0);
                    }
                };

                let items: Vec<Option<&Item>> =
                    text.iter().map(|s| db.find_item(s, None)).collect();
                println!("{items:#?}");
                println!("{filename}");

                let item_names: Vec<Option<String>> = items
                    .iter()
                    .map(|item| item.map(|item| item.drop_name.clone()))
                    .collect();

                let expected_item_names: Vec<Option<String>> = label
                    .items
                    .iter()
                    .map(|s| {
                        let normalized = normalize_string(s);
                        if normalized.is_empty() {
                            None
                        } else {
                            db.find_item(&normalized, None)
                                .map(|item| item.drop_name.clone())
                        }
                    })
                    .collect();

                if item_names == expected_item_names {
                    Ok(1)
                } else {
                    Ok(0)
                }
            })
            .filter_map(Result::ok)
            .sum();

        let success_rate = success_count as f32 / total as f32;
        assert!(success_rate > 0.95, "Success rate: {success_rate}");

        Ok(())
    }

    #[test]
    fn images() -> anyhow::Result<()> {
        let tests = ["FullScreenShot2026-02-25 22-49-36599898510.png"];
        for i in tests {
            let image_path = format!("test-images/{i}");
            let image = open_test_image(&image_path)?;

            let theme = detect_theme(&image)
                .with_context(|| format!("Failed to detect theme for image {image_path}"))?;
            println!("Theme: {theme:?}");

            let parts = extract_parts(&image, &theme);

            let ocr = Tesseract::new().context("Could not create Tesseract")?;
            ocr.init(get_tessdata_path(), "eng")
                .context("Could not initialize Tesseract")?;

            for part in parts {
                let buffer = part
                    .as_flat_samples_u8()
                    .context("Failed to get flat samples")?;

                ocr.set_image(
                    buffer.samples,
                    part.width() as i32,
                    part.height() as i32,
                    3,
                    3 * part.width() as i32,
                )
                .context("Failed to set image")?;

                let text = ocr.get_utf8_text().context("Failed to get text")?;
                println!("{text}");
            }
            println!("=================");
        }

        Ok(())
    }
}
