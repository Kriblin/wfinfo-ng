use std::error::Error;
use std::{
    panic::{self, AssertUnwindSafe},
    sync::{Arc, mpsc},
    thread::{self, sleep},
    time::{Duration, Instant},
};

mod detection;
mod triggers;

use detection::run_detection;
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
        source::{capture_image_with_origin, find_window_by_title},
    },
    config::{Args, CaptureMode, Config},
    database::{Database, cache::ensure_database_files},
    inventory::{Inventory, inventory_path},
    ocr::{init_ocr, normalize_string, reward_image_to_reward_names, shutdown_ocr},
    snapit::snap,
    ui::{
        auto_add::{AutoAddState, RewardScreen},
        main_window::MainApp,
        overlay::RewardScan,
        snapit::SnapCapture,
        state::{
            InventoryState, ScanKind, ScanOutcome, ScanStatus, WindowCaptureState, WindowTitleState,
        },
    },
};
use env_logger::{Builder, Env};
use log::{debug, error, info, warn};

#[allow(dead_code)]
fn benchmark() -> Result<(), Box<dyn Error>> {
    for _ in 0..10 {
        let image = image::open("input3.png").map_err(Box::<dyn Error>::from)?;
        println!("Converted");
        let (text, _theme) = reward_image_to_reward_names(image, None)?;
        println!("got names");
        let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
        println!("{:#?}", text);
    }

    // Clean up OCR resources
    shutdown_ocr();
    Ok(())
}

/// Runs the main app with the parsed command-line arguments.
pub fn run(args: Args) -> Result<(), Box<dyn Error>> {
    // Load configuration from file
    let config_path = Config::resolve_file_path(args.config_file.as_deref())?;

    let mut config = Config::load_from_file(&config_path).unwrap_or_else(|err| {
        eprintln!("Error loading config file: {}", err);
        eprintln!("Using default configuration");
        Config::default()
    });

    // Update configuration with command-line arguments
    config.update_from_args(&args);

    // Validate configuration
    if let Err(err) = config.validate() {
        eprintln!("Configuration error: {}", err);
        return Err(err.into());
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

    let db = Arc::new(
        Database::load_from_file(&prices_path, &items_path).map_err(Box::<dyn Error>::from)?,
    );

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

    let options = eframe::NativeOptions {
        // Overlays are transparent. egui-wgpu only gives a window a surface with alpha when the
        // root window is transparent; the main window paints its own background.
        viewport: eframe::egui::ViewportBuilder::default().with_transparent(true),
        event_loop_builder: x11_event_loop_hook(),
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
            let auto_add_thread = auto_add.clone();
            let scan_status_thread = scan_status.clone();
            let window_title_thread = window_title_state.clone();
            let window_capture_thread = window_capture_state.clone();
            let db_thread = db.clone();
            let config_thread = config_clone.clone();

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
                                &config_thread,
                                &window_title_thread.get(),
                                &window_capture_thread,
                                &db_thread,
                                &snapit_sender,
                            )
                        } else {
                            run_reward_scan(
                                trigger,
                                kind,
                                &config_thread,
                                &window_title_thread,
                                &window_capture_thread,
                                &db_thread,
                                &screen_state,
                                &reward_sender,
                                &auto_add_thread,
                            )
                        }
                    }))
                    .unwrap_or_else(|payload| {
                        let message = payload
                            .downcast_ref::<&str>()
                            .map(|message| message.to_string())
                            .or_else(|| payload.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "unknown panic".to_string());
                        error!("Scan crashed: {message}");
                        ScanOutcome::Failed("The scan crashed, see the log".to_string())
                    });

                    scan_status_thread.finished(outcome, Instant::now());
                }
            });

            Ok(Box::new(
                MainApp::new(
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
                .with_snapit_receiver(snapit_receiver),
            ))
        }),
    )
    .map_err(|e| Box::new(e) as Box<dyn Error>)?;

    // Clean up OCR resources
    shutdown_ocr();
    Ok(())
}

/// Whether the UI should run on X11, which under Wayland means XWayland.
///
/// Wayland lets no window stay on top of others or choose its position, so overlays would be
/// hidden behind the game and Snap-it labels would not line up with the tiles. Warframe runs
/// under XWayland, as do the global hotkeys, so the UI does too when an X server is available.
/// `WFINFO_RS_BACKEND=wayland` keeps the default backend.
#[cfg_attr(
    not(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    )),
    allow(dead_code)
)]
fn prefer_x11_backend(has_x_display: bool, backend: Option<&str>) -> bool {
    has_x_display && !backend.is_some_and(|backend| backend.eq_ignore_ascii_case("wayland"))
}

/// The event-loop hook that selects winit's X11 backend, when it should (see `prefer_x11_backend`).
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn x11_event_loop_hook() -> Option<eframe::EventLoopBuilderHook> {
    let use_x11 = prefer_x11_backend(
        std::env::var_os("DISPLAY").is_some(),
        std::env::var("WFINFO_RS_BACKEND").ok().as_deref(),
    );
    info!("UI backend: {}", if use_x11 { "X11" } else { "default" });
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
fn x11_event_loop_hook() -> Option<eframe::EventLoopBuilderHook> {
    None
}

/// Captures the reward screen and recognises its rewards, retrying an automatic capture that
/// finds none while the screen is still open.
#[allow(clippy::too_many_arguments)]
fn run_reward_scan(
    trigger: CaptureTrigger,
    kind: ScanKind,
    config: &Config,
    window_title: &WindowTitleState,
    window_capture: &WindowCaptureState,
    database: &Database,
    screen_state: &RewardScreenState,
    reward_sender: &mpsc::Sender<RewardScan>,
    auto_add: &AutoAddState,
) -> ScanOutcome {
    let outcome;

    let mut retries_done = 0;
    loop {
        info!("Capturing from trigger: {:?} kind: {:?}", trigger, kind);
        let current_title = window_title.get();
        let (image, origin) =
            match capture_image_with_origin(&config.capture_mode, &current_title, window_capture) {
                Ok(capture) => capture,
                Err(err) => {
                    // Not finding the window will not fix itself within a retry.
                    error!("{err}");
                    outcome = ScanOutcome::Failed(err.to_string());
                    break;
                }
            };

        let result = run_detection(image.clone(), database);
        let rewards_found = matches!(&result, Ok((rewards, _, _)) if !rewards.is_empty());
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
            Ok((rewards, theme, raw_text)) => {
                outcome = if rewards.is_empty() {
                    ScanOutcome::Empty
                } else {
                    ScanOutcome::Found(rewards.len())
                };
                if config.save_screenshots
                    && let Err(e) = save_screenshot_and_label(&image, &theme, &raw_text)
                {
                    error!("Failed to save screenshot: {}", e);
                }
                let screen = RewardScreen {
                    origin,
                    width: image.width(),
                    height: image.height(),
                    // One OCR text per card, recognised or not.
                    slot_count: raw_text.len(),
                };
                auto_add.record(rewards.clone(), screen, Instant::now());
                if let Err(e) = reward_sender.send(RewardScan { rewards }) {
                    error!("Failed to send rewards to UI: {}", e);
                }
            }
            Err(e) => {
                error!("Error during detection: {}", e);
                outcome = ScanOutcome::Failed(e.to_string());
            }
        }
        break;
    }

    outcome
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
                return ScanOutcome::Failed(err.to_string());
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
    fn x11_backend_is_preferred_when_available() {
        assert!(prefer_x11_backend(true, None));
        assert!(prefer_x11_backend(true, Some("x11")));
        assert!(!prefer_x11_backend(true, Some("wayland")));
        assert!(!prefer_x11_backend(true, Some("Wayland")));
        assert!(!prefer_x11_backend(false, None));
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

    /// Opens and decodes an image from `test-images/`.
    ///
    /// The images are stored in Git LFS. Without LFS, the files are small text pointers,
    /// which would otherwise fail with an unhelpful "Invalid PNG signature" error.
    fn open_test_image(path: &str) -> Result<image::DynamicImage, String> {
        if std::fs::read(path)
            .map(|bytes| bytes.starts_with(b"version https://git-lfs"))
            .unwrap_or(false)
        {
            panic!(
                "{path} is a Git LFS pointer, not an image. Run `git lfs install && git lfs pull`."
            );
        }
        ImageReader::open(path)
            .map_err(|e| format!("Failed to open image {path}: {e}"))?
            .decode()
            .map_err(|e| format!("Failed to decode image {path}: {e}"))
    }

    #[test]
    fn single_image() -> Result<(), Box<dyn Error>> {
        let image = open_test_image("test-images/FullScreenShot2026-02-25 22-36-26255760907.png")?;

        let (text, _theme) = reward_image_to_reward_names(image, None)?;
        let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
        println!("{:#?}", text);

        let db = Database::load_test_data()?;
        let items: Vec<_> = text.iter().map(|s| db.find_item(s, None)).collect();
        println!("{:#?}", items);

        assert_eq!(
            items[0].ok_or("Didn't find item 0")?.drop_name,
            "Daikyu Prime Blueprint"
        );
        assert_eq!(
            items[1].ok_or("Didn't find item 1")?.drop_name,
            "Forma Blueprint"
        );
        assert_eq!(
            items[2].ok_or("Didn't find item 2")?.drop_name,
            "Forma Blueprint"
        );
        assert_eq!(
            items[3].ok_or("Didn't find item 3")?.drop_name,
            "Sevagoth Prime Blueprint"
        );

        Ok(())
    }

    #[test]
    #[allow(dead_code)]
    fn wfi_images_exact() -> Result<(), Box<dyn Error>> {
        let labels: IndexMap<String, Label> = serde_json::from_str(
            &read_to_string("test-images/labels.json")
                .map_err(|e| format!("Failed to read labels file: {}", e))?,
        )?;

        for (filename, label) in labels {
            let image = open_test_image(&format!("test-images/{filename}"))?;

            let (text, _theme) = reward_image_to_reward_names(image, None)?;
            let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
            println!("{:#?}", text);

            let db = Database::load_test_data()?;
            let items: Vec<Option<&Item>> = text.iter().map(|s| db.find_item(s, None)).collect();
            println!("{:#?}", items);
            println!("{}", filename);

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

            for (result, expectation) in item_names.into_iter().zip(expected_item_names) {
                assert_eq!(result, expectation)
            }
        }

        Ok(())
    }

    #[test]
    fn wfi_images_99_percent() -> Result<(), Box<dyn Error>> {
        // Skip this dataset-heavy test when images are not present in the repo
        let has_images = std::fs::read_dir("test-images")
            .ok()
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .any(|p| matches!(p.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()), Some(ext) if ext == "png" || ext == "jpg" || ext == "jpeg"))
            })
            .unwrap_or(false);
        if !has_images {
            eprintln!("Skipping wfi_images_99_percent: no images found in 'test-images/'");
            return Ok(());
        }

        let labels: BTreeMap<String, Label> = serde_json::from_str(
            &read_to_string("test-images/labels.json")
                .map_err(|e| format!("Failed to read labels file: {}", e))?,
        )?;

        let total = labels.len();
        let success_count: usize = labels
            .into_par_iter()
            .map(
                |(filename, label)| -> Result<usize, Box<dyn Error + Send + Sync>> {
                    let image = open_test_image(&format!("test-images/{filename}"))?;

                    let (text, _theme) = match reward_image_to_reward_names(image, None) {
                        Ok(res) => res,
                        Err(e) => {
                            println!("Error processing image {}: {}", filename, e);
                            return Ok(0);
                        }
                    };

                    let text: Vec<_> = text.iter().map(|s| normalize_string(s)).collect();
                    println!("{:#?}", text);

                    let db = match Database::load_test_data() {
                        Ok(db) => db,
                        Err(e) => {
                            println!("Error loading database for image {}: {}", filename, e);
                            return Ok(0);
                        }
                    };

                    let items: Vec<Option<&Item>> =
                        text.iter().map(|s| db.find_item(s, None)).collect();
                    println!("{:#?}", items);
                    println!("{}", filename);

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
                },
            )
            .filter_map(Result::ok)
            .sum();

        let success_rate = success_count as f32 / total as f32;
        assert!(success_rate > 0.95, "Success rate: {success_rate}");

        Ok(())
    }

    #[test]
    #[allow(dead_code)]
    fn images() -> Result<(), Box<dyn Error>> {
        let tests = ["FullScreenShot2026-02-25 22-49-36599898510.png"];
        for i in tests {
            let image_path = format!("test-images/{}", i);
            let image = open_test_image(&image_path)?;

            let theme = detect_theme(&image)
                .map_err(|e| format!("Failed to detect theme for image {}: {}", image_path, e))?;
            println!("Theme: {:?}", theme);

            let parts = extract_parts(&image, theme);

            let ocr = Tesseract::new().map_err(|e| format!("Could not create Tesseract: {}", e))?;
            ocr.init(get_tessdata_path(), "eng")
                .map_err(|e| format!("Could not initialize Tesseract: {}", e))?;

            for part in parts {
                let buffer = part
                    .as_flat_samples_u8()
                    .ok_or("Failed to get flat samples")?;

                ocr.set_image(
                    buffer.samples,
                    part.width() as i32,
                    part.height() as i32,
                    3,
                    3 * part.width() as i32,
                )
                .map_err(|e| format!("Failed to set image: {}", e))?;

                let text = ocr
                    .get_utf8_text()
                    .map_err(|e| format!("Failed to get text: {}", e))?;
                println!("{}", text);
            }
            println!("=================");
        }

        Ok(())
    }
}
