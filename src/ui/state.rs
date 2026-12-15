use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use eframe::egui;
use log::error;

use crate::{
    inventory::Inventory,
    ui::{overlay::Reward, theme::Tone},
};

#[derive(Debug, Default)]
pub struct LastCaptureState {
    rewards: Option<Vec<Reward>>,
}

impl LastCaptureState {
    pub fn update(&mut self, rewards: Vec<Reward>) {
        if !rewards.is_empty() {
            self.rewards = Some(rewards);
        }
    }

    pub fn rewards(&self) -> Option<&[Reward]> {
        self.rewards.as_deref()
    }

    pub fn rewards_mut(&mut self) -> Option<&mut [Reward]> {
        self.rewards.as_deref_mut()
    }
}

/// Inventory shared between the main window, the inventory window and the overlay.
///
/// Every change is saved right away. `revision` increases on each change, so views can tell
/// when derived data (such as reward ownership) has to be recomputed.
#[derive(Clone, Debug)]
pub struct InventoryState {
    inventory: Arc<Mutex<Inventory>>,
    path: Option<Arc<PathBuf>>,
    revision: Arc<AtomicU64>,
    last_error: Arc<Mutex<Option<String>>>,
}

impl InventoryState {
    /// Inventory backed by the file at `path`.
    pub fn new(inventory: Inventory, path: PathBuf) -> Self {
        Self::build(inventory, Some(Arc::new(path)))
    }

    /// Inventory that is never written to disk.
    pub fn in_memory(inventory: Inventory) -> Self {
        Self::build(inventory, None)
    }

    fn build(inventory: Inventory, path: Option<Arc<PathBuf>>) -> Self {
        Self {
            inventory: Arc::new(Mutex::new(inventory)),
            path,
            revision: Arc::new(AtomicU64::new(0)),
            last_error: Arc::new(Mutex::new(None)),
        }
    }

    pub fn read<R>(&self, f: impl FnOnce(&Inventory) -> R) -> R {
        let guard = self
            .inventory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&guard)
    }

    /// Applies `f` to the inventory and saves it if it changed.
    pub fn update<R>(&self, f: impl FnOnce(&mut Inventory) -> R) -> R {
        let mut guard = self
            .inventory
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = guard.clone();
        let result = f(&mut guard);
        if *guard == before {
            return result;
        }
        self.revision.fetch_add(1, Ordering::SeqCst);

        if let Some(path) = &self.path {
            let save_result = guard.save(path);
            drop(guard);
            let message = save_result.err().map(|err| {
                error!("Failed to save inventory: {err:#}");
                format!("Failed to save inventory: {err:#}")
            });
            if let Ok(mut last_error) = self.last_error.lock() {
                *last_error = message;
            }
        }
        result
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    pub fn path(&self) -> Option<&PathBuf> {
        self.path.as_deref()
    }

    /// Shows an error in the UI, e.g. when the inventory file could not be loaded.
    pub fn set_error(&self, message: String) {
        if let Ok(mut last_error) = self.last_error.lock() {
            *last_error = Some(message);
        }
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|error| error.clone())
    }

    /// Hides the last error until the next one.
    pub fn clear_error(&self) {
        if let Ok(mut last_error) = self.last_error.lock() {
            *last_error = None;
        }
    }
}

/// What started a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanKind {
    /// A reward screen was found in the game log.
    Reward,
    /// The detection hotkey was pressed.
    Manual,
    /// The Snap-it hotkey was pressed on the inventory screen.
    SnapIt,
}

/// How a scan ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanOutcome {
    /// This many rewards or parts were recognised.
    Found(usize),
    /// The screenshot was read, but nothing was recognised.
    Empty,
    /// The capture or the recognition failed.
    Failed(String),
}

/// The step of the detection pipeline the status is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ScanStage {
    Waiting,
    Screen,
    Scanning,
    Result,
}

/// What the status bar and the in-game pill show, derived from [`ScanStatus`].
#[derive(Clone, Debug, PartialEq)]
pub struct StatusView {
    pub stage: ScanStage,
    pub tone: Tone,
    pub glyph: &'static str,
    pub label: String,
    pub detail: String,
    /// Share of the reward selection time that is left, from 1 to 0, while a screen is open.
    pub countdown: Option<f32>,
    /// When this view changes on its own, such as a result expiring. `None` if it only
    /// changes through a new event.
    pub next_change: Option<Duration>,
}

impl StatusView {
    /// Whether the pill over the game should be shown.
    pub fn shows_in_game(&self) -> bool {
        self.stage != ScanStage::Waiting
    }
}

/// How long the reward screen lets the player choose.
pub const SELECTION_TIME: Duration = Duration::from_secs(15);
/// After this long without a close line, a reward screen is taken as closed.
pub const SCREEN_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a scan result stays in the status.
pub const RESULT_HOLD: Duration = Duration::from_secs(4);
/// How often an animated countdown is repainted.
const COUNTDOWN_FRAME: Duration = Duration::from_millis(100);

/// Whether the game log is watched for reward screens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum LogWatch {
    /// No game log is configured.
    #[default]
    NotSet,
    Watching,
    /// A game log is configured but cannot be watched.
    Failed(String),
}

#[derive(Debug, Default)]
struct ScanStatusInner {
    log: LogWatch,
    screen_since: Option<Instant>,
    scanning: Option<(Instant, ScanKind)>,
    last: Option<(Instant, ScanKind, ScanOutcome)>,
}

/// Where detection is: watching, reward screen open, scanning, or a result.
///
/// Shared by the log watcher, the capture thread and the UI. Every change repaints the UI once
/// a context is attached, and calls the listeners added with [`Self::on_change`].
#[derive(Clone, Debug, Default)]
pub struct ScanStatus {
    inner: Arc<Mutex<ScanStatusInner>>,
    repaint: Arc<OnceLock<egui::Context>>,
    listeners: Arc<Mutex<Vec<ChangeListener>>>,
}

/// A function called on every change of a [`ScanStatus`].
struct ChangeListener(Box<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for ChangeListener {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ChangeListener")
    }
}

impl ScanStatus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Repaints `ctx` on every change.
    pub fn attach(&self, ctx: egui::Context) {
        let _ = self.repaint.set(ctx);
    }

    /// Calls `listener` on every change, from the thread that makes it.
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
    pub fn on_change(&self, listener: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push(ChangeListener(Box::new(listener)));
        }
    }

    fn change(&self, f: impl FnOnce(&mut ScanStatusInner)) {
        if let Ok(mut inner) = self.inner.lock() {
            f(&mut inner);
        }
        if let Some(ctx) = self.repaint.get() {
            ctx.request_repaint();
        }
        if let Ok(listeners) = self.listeners.lock() {
            for listener in listeners.iter() {
                (listener.0)();
            }
        }
    }

    /// The game log is being watched, so reward screens are found automatically.
    pub fn set_log_watching(&self) {
        self.change(|inner| inner.log = LogWatch::Watching);
    }

    /// The configured game log cannot be watched (anymore).
    pub fn set_log_failed(&self, error: impl Into<String>) {
        let error = error.into();
        self.change(|inner| inner.log = LogWatch::Failed(error));
    }

    pub fn screen_opened(&self, now: Instant) {
        self.change(|inner| inner.screen_since = Some(now));
    }

    pub fn screen_closed(&self) {
        self.change(|inner| inner.screen_since = None);
    }

    pub fn scanning(&self, kind: ScanKind, now: Instant) {
        self.change(|inner| inner.scanning = Some((now, kind)));
    }

    pub fn finished(&self, outcome: ScanOutcome, now: Instant) {
        self.change(|inner| {
            let kind = inner
                .scanning
                .take()
                .map_or(ScanKind::Manual, |(_, kind)| kind);
            inner.last = Some((now, kind, outcome));
        });
    }

    pub fn log_watched(&self) -> bool {
        self.inner
            .lock()
            .is_ok_and(|inner| inner.log == LogWatch::Watching)
    }

    /// Why the configured game log is not watched, if it failed.
    pub fn log_problem(&self) -> Option<String> {
        let inner = self.inner.lock().ok()?;
        match &inner.log {
            LogWatch::Failed(error) => Some(error.clone()),
            LogWatch::NotSet | LogWatch::Watching => None,
        }
    }

    pub fn view(&self, now: Instant) -> StatusView {
        let Ok(inner) = self.inner.lock() else {
            return StatusView {
                stage: ScanStage::Waiting,
                tone: Tone::Error,
                glyph: "✕",
                label: "STATUS UNAVAILABLE".to_string(),
                detail: String::new(),
                countdown: None,
                next_change: None,
            };
        };
        status_view(&inner, now)
    }
}

fn status_view(inner: &ScanStatusInner, now: Instant) -> StatusView {
    let screen_age = inner
        .screen_since
        .map(|since| now.saturating_duration_since(since))
        .filter(|age| *age < SCREEN_TIMEOUT);
    let countdown = screen_age
        .filter(|age| *age < SELECTION_TIME)
        .map(|age| 1.0 - age.as_secs_f32() / SELECTION_TIME.as_secs_f32());
    let screen_expiry = screen_age.map(|age| SCREEN_TIMEOUT.saturating_sub(age));
    let animate = |other: Option<Duration>| {
        if countdown.is_some() {
            Some(COUNTDOWN_FRAME)
        } else {
            other
        }
    };

    if let Some((_, kind)) = inner.scanning {
        let (label, detail) = match kind {
            ScanKind::SnapIt => ("SNAP-IT", "Reading the inventory"),
            ScanKind::Reward | ScanKind::Manual => ("SCANNING", "Reading the reward screen"),
        };
        return StatusView {
            stage: ScanStage::Scanning,
            tone: Tone::Working,
            glyph: "◌",
            label: label.to_string(),
            detail: detail.to_string(),
            countdown,
            next_change: animate(screen_expiry),
        };
    }

    if let Some((at, kind, outcome)) = &inner.last {
        let age = now.saturating_duration_since(*at);
        // A reward scan of the open screen stays shown until the screen closes: no other scan
        // follows for it.
        let scanned_this_screen = *kind != ScanKind::SnapIt
            && screen_age.is_some()
            && inner.screen_since.is_some_and(|since| *at >= since);
        if age < RESULT_HOLD || scanned_this_screen {
            let parts = if *kind == ScanKind::SnapIt {
                "PART"
            } else {
                "REWARD"
            };
            let (tone, glyph, label, detail) = match outcome {
                ScanOutcome::Found(count) => (
                    Tone::Success,
                    "✓",
                    format!("{count} {parts}{}", if *count == 1 { "" } else { "S" }),
                    if *kind == ScanKind::SnapIt {
                        "See the Snap-it window".to_string()
                    } else {
                        "Values are on screen".to_string()
                    },
                ),
                ScanOutcome::Empty => (
                    Tone::Working,
                    "!",
                    format!("NO {parts}S FOUND"),
                    "Is the screen fully visible?".to_string(),
                ),
                ScanOutcome::Failed(message) => {
                    (Tone::Error, "✕", "SCAN FAILED".to_string(), message.clone())
                }
            };
            return StatusView {
                stage: ScanStage::Result,
                tone,
                glyph,
                label,
                detail,
                countdown,
                next_change: if scanned_this_screen {
                    animate(screen_expiry)
                } else {
                    animate(Some(RESULT_HOLD.saturating_sub(age)))
                },
            };
        }
    }

    if screen_age.is_some() {
        return StatusView {
            stage: ScanStage::Screen,
            tone: Tone::Value,
            glyph: "◆",
            label: "REWARD SCREEN".to_string(),
            detail: "Scan starts in a moment".to_string(),
            countdown,
            next_change: animate(screen_expiry),
        };
    }

    let (tone, label, detail) = match inner.log {
        LogWatch::Watching => (Tone::Neutral, "WATCHING", "Waiting for a reward screen"),
        LogWatch::NotSet => (
            Tone::Neutral,
            "HOTKEY ONLY",
            "Game log not set: scans start by hotkey",
        ),
        LogWatch::Failed(_) => (
            Tone::Working,
            "LOG NOT WATCHED",
            "Game log unreadable: scans start by hotkey",
        ),
    };
    StatusView {
        stage: ScanStage::Waiting,
        tone,
        glyph: "●",
        label: label.to_string(),
        detail: detail.to_string(),
        countdown: None,
        next_change: None,
    }
}

#[derive(Clone, Debug, Default)]
pub struct WindowTitleState {
    title: Arc<Mutex<String>>,
}

impl WindowTitleState {
    pub fn new(initial: String) -> Self {
        Self {
            title: Arc::new(Mutex::new(initial)),
        }
    }

    pub fn get(&self) -> String {
        self.title.lock().map_or_default(|guard| guard.clone())
    }

    pub fn set(&self, value: String) {
        if let Ok(mut guard) = self.title.lock() {
            *guard = value;
        }
    }
}

#[derive(Clone, Debug)]
pub struct WindowCaptureState {
    status: Arc<Mutex<WindowCaptureStatus>>,
}

#[derive(Clone, Debug)]
struct WindowCaptureStatus {
    found: bool,
    window_title: String,
}

impl WindowCaptureState {
    pub fn new(initial_window: String) -> Self {
        Self {
            status: Arc::new(Mutex::new(WindowCaptureStatus {
                found: false,
                window_title: initial_window,
            })),
        }
    }

    pub fn set_found(&self, window_title: String) {
        self.set_status(true, window_title);
    }

    pub fn set_not_found(&self, window_title: String) {
        self.set_status(false, window_title);
    }

    /// Whether the window (or monitor) to capture was found.
    pub fn is_found(&self) -> bool {
        self.status.lock().is_ok_and(|status| status.found)
    }

    pub fn status_label(&self) -> String {
        self.status.lock().map_or_else(
            |_| "Capture status unavailable".to_string(),
            |status| {
                if status.found {
                    if status.window_title == "Primary Monitor" {
                        "Monitor Capture attached".to_string()
                    } else {
                        "Window Capture attached".to_string()
                    }
                } else {
                    format!("No Window '{}' found", status.window_title)
                }
            },
        )
    }

    fn set_status(&self, found: bool, window_title: String) {
        if let Ok(mut guard) = self.status.lock() {
            guard.found = found;
            guard.window_title = window_title;
        }
    }
}

pub struct MainUiState {
    pub scan: ScanStatus,
    pub last_error: Option<String>,
}

impl MainUiState {
    pub fn new(scan: ScanStatus) -> Self {
        Self {
            scan,
            last_error: None,
        }
    }

    pub fn open_settings(&mut self) {
        self.last_error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reward(name: &str) -> Reward {
        Reward {
            name: name.to_string(),
            item_name: name.to_string(),
            ownership: None,
            platinum: 10.0,
            ducats: 15,
            is_best: false,
            set_info: String::new(),
            slot: 0,
        }
    }

    #[test]
    fn last_capture_state_replaces_previous_rewards() {
        let mut state = LastCaptureState::default();
        assert!(state.rewards().is_none());

        state.update(vec![reward("First")]);
        state.update(vec![reward("Second")]);

        assert_eq!(state.rewards(), Some(&[reward("Second")][..]));
    }

    #[test]
    fn last_capture_state_ignores_empty_capture_without_previous_result() {
        let mut state = LastCaptureState::default();
        assert!(state.rewards().is_none());

        state.update(Vec::new());

        assert!(state.rewards().is_none());
    }

    #[test]
    fn last_capture_state_keeps_previous_result_after_empty_capture() {
        let mut state = LastCaptureState::default();
        state.update(vec![reward("Previous")]);

        state.update(Vec::new());

        assert_eq!(state.rewards(), Some(&[reward("Previous")][..]));
    }

    #[test]
    fn inventory_state_shares_changes_and_tracks_revision() {
        let state = InventoryState::in_memory(Inventory::default());
        let clone = state.clone();
        assert_eq!(state.revision(), 0);

        clone.update(|inventory| inventory.adjust("Afuris Prime Barrel", 1));
        assert_eq!(
            state.read(|inventory| inventory.owned("Afuris Prime Barrel")),
            1
        );
        assert_eq!(state.revision(), 1);

        // A no-op update does not bump the revision.
        state.update(|inventory| inventory.adjust("Afuris Prime Link", -1));
        assert_eq!(state.revision(), 1);
    }

    fn view_at(status: &ScanStatus, start: Instant, seconds: f32) -> StatusView {
        status.view(start + Duration::from_secs_f32(seconds))
    }

    #[test]
    fn scan_status_calls_its_listeners_on_every_change() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let status = ScanStatus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        status.on_change(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        status.screen_opened(Instant::now());
        status.screen_closed();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn scan_status_waits_until_a_screen_opens() {
        let status = ScanStatus::new();
        let now = Instant::now();
        let view = status.view(now);
        assert_eq!(view.stage, ScanStage::Waiting);
        assert_eq!(view.label, "HOTKEY ONLY");
        assert!(!view.shows_in_game());

        status.set_log_watching();
        assert_eq!(status.view(now).label, "WATCHING");
        assert_eq!(status.view(now).next_change, None);
        assert!(status.log_watched());

        status.set_log_failed("File watcher stopped");
        let view = status.view(now);
        assert_eq!(view.label, "LOG NOT WATCHED");
        assert_eq!(view.tone, Tone::Working);
        assert!(!status.log_watched());
        assert_eq!(
            status.log_problem().as_deref(),
            Some("File watcher stopped")
        );
    }

    #[test]
    fn scan_status_follows_a_reward_screen() {
        let status = ScanStatus::new();
        let start = Instant::now();

        status.screen_opened(start);
        let view = view_at(&status, start, 3.0);
        assert_eq!(view.stage, ScanStage::Screen);
        assert_eq!(view.tone, Tone::Value);
        assert!(view.shows_in_game());
        let countdown = view.countdown.unwrap();
        assert!((countdown - 0.8).abs() < 0.001, "{countdown}");

        status.scanning(ScanKind::Reward, start + Duration::from_secs(4));
        let view = view_at(&status, start, 4.5);
        assert_eq!(view.stage, ScanStage::Scanning);
        assert!(view.countdown.is_some());

        status.finished(ScanOutcome::Found(4), start + Duration::from_secs(5));
        let view = view_at(&status, start, 6.0);
        assert_eq!(view.stage, ScanStage::Result);
        assert_eq!(view.tone, Tone::Success);
        assert_eq!(view.label, "4 REWARDS");

        // The result stays while the screen is open, past the usual hold.
        let view = view_at(&status, start, 11.0);
        assert_eq!(view.stage, ScanStage::Result);
        assert_eq!(view.label, "4 REWARDS");
        assert!(view.next_change.is_some());
        status.screen_closed();
        assert_eq!(view_at(&status, start, 11.5).stage, ScanStage::Waiting);
    }

    #[test]
    fn scan_status_does_not_hold_an_earlier_result_for_a_new_screen() {
        let status = ScanStatus::new();
        let start = Instant::now();

        status.scanning(ScanKind::Manual, start);
        status.finished(ScanOutcome::Found(2), start);
        status.screen_opened(start + Duration::from_secs(1));

        assert_eq!(view_at(&status, start, 2.0).stage, ScanStage::Result);
        let view = view_at(&status, start, 5.0);
        assert_eq!(view.stage, ScanStage::Screen);
        assert_eq!(view.detail, "Scan starts in a moment");
    }

    #[test]
    fn scan_status_expires_a_screen_without_close_line() {
        let status = ScanStatus::new();
        let start = Instant::now();
        status.screen_opened(start);

        let view = view_at(&status, start, 20.0);
        assert_eq!(view.stage, ScanStage::Screen);
        assert_eq!(view.countdown, None, "the selection time is over");
        assert_eq!(view.next_change, Some(Duration::from_secs(10)));

        assert_eq!(view_at(&status, start, 30.0).stage, ScanStage::Waiting);
    }

    #[test]
    fn scan_status_reports_empty_and_failed_scans() {
        let status = ScanStatus::new();
        let start = Instant::now();

        status.scanning(ScanKind::SnapIt, start);
        assert_eq!(status.view(start).label, "SNAP-IT");
        status.finished(ScanOutcome::Found(1), start);
        assert_eq!(status.view(start).label, "1 PART");

        status.scanning(ScanKind::Manual, start);
        status.finished(ScanOutcome::Empty, start);
        let view = status.view(start);
        assert_eq!(view.tone, Tone::Working);
        assert_eq!(view.label, "NO REWARDS FOUND");

        status.finished(ScanOutcome::Failed("No window".to_string()), start);
        let view = status.view(start);
        assert_eq!(view.tone, Tone::Error);
        assert_eq!(view.detail, "No window");
        assert_eq!(view.next_change, Some(RESULT_HOLD));

        assert_eq!(view_at(&status, start, 4.0).stage, ScanStage::Waiting);
    }

    #[test]
    fn open_settings_clears_previous_error() {
        let mut state = MainUiState::new(ScanStatus::new());
        state.last_error = Some("previous".to_string());

        state.open_settings();

        assert!(state.last_error.is_none());
    }

    #[test]
    fn window_title_state_updates_across_clones() {
        let state = WindowTitleState::new("Warframe".to_string());
        let clone = state.clone();

        assert_eq!(state.get(), "Warframe");
        clone.set("Warframe Test".to_string());

        assert_eq!(state.get(), "Warframe Test");
        assert_eq!(clone.get(), "Warframe Test");
    }

    #[test]
    fn window_capture_state_reports_status() {
        let state = WindowCaptureState::new("Warframe".to_string());
        assert_eq!(state.status_label(), "No Window 'Warframe' found");

        state.set_found("Warframe".to_string());
        assert_eq!(state.status_label(), "Window Capture attached");

        state.set_found("Primary Monitor".to_string());
        assert_eq!(state.status_label(), "Monitor Capture attached");

        state.set_not_found("Warframe Test".to_string());
        assert_eq!(state.status_label(), "No Window 'Warframe Test' found");
    }
}
