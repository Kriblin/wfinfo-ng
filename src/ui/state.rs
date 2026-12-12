use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use log::error;

use crate::{inventory::Inventory, ui::overlay::Reward};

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
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&guard)
    }

    /// Applies `f` to the inventory and saves it if it changed.
    pub fn update<R>(&self, f: impl FnOnce(&mut Inventory) -> R) -> R {
        let mut guard = self
            .inventory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
}

#[derive(Clone, Debug, Default)]
pub struct DetectionState {
    running: Arc<AtomicBool>,
}

impl DetectionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn status_label(&self) -> &'static str {
        if self.is_running() { "Running" } else { "Idle" }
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
        self.title
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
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

    pub fn status_label(&self) -> String {
        self.status
            .lock()
            .map(|status| {
                if status.found {
                    if status.window_title == "Primary Monitor" {
                        "Monitor Capture attached".to_string()
                    } else {
                        "Window Capture attached".to_string()
                    }
                } else {
                    format!("No Window '{}' found", status.window_title)
                }
            })
            .unwrap_or_else(|_| "Capture status unavailable".to_string())
    }

    fn set_status(&self, found: bool, window_title: String) {
        if let Ok(mut guard) = self.status.lock() {
            guard.found = found;
            guard.window_title = window_title;
        }
    }
}

pub struct MainUiState {
    pub detection: DetectionState,
    pub last_error: Option<String>,
}

impl MainUiState {
    pub fn new(detection: DetectionState) -> Self {
        Self {
            detection,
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

    #[test]
    fn detection_state_tracks_running() {
        let state = DetectionState::new();
        assert!(!state.is_running());

        state.set_running(true);
        assert!(state.is_running());
        assert_eq!(state.status_label(), "Running");

        state.set_running(false);
        assert!(!state.is_running());
        assert_eq!(state.status_label(), "Idle");
    }

    #[test]
    fn open_settings_clears_previous_error() {
        let detection = DetectionState::new();
        let mut state = MainUiState::new(detection);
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
