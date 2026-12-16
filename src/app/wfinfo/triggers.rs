use std::{
    fs::File,
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, sleep},
    time::{Duration, Instant},
};

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use log::{debug, error, info, warn};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::ui::{
    auto_add::{AutoAddState, ClickTracking},
    state::{SCREEN_TIMEOUT, ScanStatus},
};

/// Log lines that mean a relic reward screen is shown. One screen writes several of them.
const OPEN_MARKERS: [&str; 3] = [
    "Created /Lotus/Interface/ProjectionRewardChoice.swf",
    "Got rewards",
    "Pause countdown done",
];
/// Log line written when the reward screen closes.
const CLOSE_MARKER: &str = "Relic reward screen shut down";
/// Log lines written when a mission ends, after which WFinfo shows the auto add window.
const MISSION_END_MARKERS: [&str; 2] = ["MatchingService::EndSession", "Relic timer closed"];

/// What started a capture.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum CaptureTrigger {
    /// A reward screen was found in the game log.
    Automatic,
    /// The detection hotkey was pressed.
    Manual,
    /// The Snap-it hotkey was pressed on the inventory screen.
    SnapIt,
}

/// Whether a reward screen is open, according to the game log. Shared with the capture thread,
/// which uses it to decide whether a capture without rewards is worth retrying.
#[derive(Clone, Debug, Default)]
pub(super) struct RewardScreenState(Arc<AtomicBool>);

impl RewardScreenState {
    pub(super) fn is_open(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    fn set_open(&self, open: bool) {
        self.0.store(open, Ordering::SeqCst);
    }
}

/// Makes sure one reward screen starts only one capture.
///
/// A screen without a close line counts as closed after [`SCREEN_TIMEOUT`].
struct RewardScreenTracker {
    open_since: Option<Instant>,
    state: RewardScreenState,
    /// Shows the open screen in the UI.
    status: ScanStatus,
    /// Learns when the screen closes and the mission ends.
    auto_add: AutoAddState,
}

impl RewardScreenTracker {
    /// Returns true if this line should start a capture.
    fn on_line(&mut self, line: &str, now: Instant) -> bool {
        if line.contains(CLOSE_MARKER) {
            self.open_since = None;
            self.state.set_open(false);
            self.status.screen_closed();
            self.auto_add.screen_closed();
            return false;
        }
        if MISSION_END_MARKERS
            .iter()
            .any(|marker| line.contains(marker))
        {
            debug!("Mission ended: {line}");
            self.auto_add.mission_ended();
            return false;
        }
        if !OPEN_MARKERS.iter().any(|marker| line.contains(marker)) {
            return false;
        }

        let already_open = self
            .open_since
            .is_some_and(|since| now.saturating_duration_since(since) < SCREEN_TIMEOUT);
        if already_open {
            debug!("Reward screen already being handled, ignoring: {line}");
            return false;
        }
        self.open_since = Some(now);
        self.state.set_open(true);
        self.status.screen_opened(now);
        true
    }
}

/// Reads the complete lines after `position`.
///
/// Returns the lines and the position after the last complete line. A partial last line is
/// left for the next call, so a line written in two parts is not read as two broken halves.
/// If the file got shorter (the game started a new log), reading starts over from the beginning.
fn read_new_lines(path: &Path, position: u64) -> io::Result<(Vec<String>, u64)> {
    let mut file = File::open(path)?;
    let position = if file.metadata()?.len() < position {
        info!("{} was truncated, reading from the start", path.display());
        0
    } else {
        position
    };
    file.seek(SeekFrom::Start(position))?;

    let mut reader = BufReader::new(file);
    let mut lines = Vec::new();
    let mut consumed = position;
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        let read = reader.read_until(b'\n', &mut buffer)?;
        if read == 0 || buffer.last() != Some(&b'\n') {
            break;
        }
        consumed += read as u64;
        let line = String::from_utf8_lossy(&buffer);
        lines.push(line.trim_end_matches(['\n', '\r']).to_string());
    }
    Ok((lines, consumed))
}

pub(super) fn log_watcher(
    path: PathBuf,
    event_sender: mpsc::Sender<CaptureTrigger>,
    capture_delay_ms: u64,
    screen_state: RewardScreenState,
    status: ScanStatus,
    auto_add: AutoAddState,
) {
    debug!("Path: {}", path.display());
    let mut position = match File::open(&path).and_then(|mut file| file.seek(SeekFrom::End(0))) {
        Ok(position) => position,
        Err(err) => {
            error!("Failed to open file {}: {}", path.display(), err);
            status.set_log_failed(format!("Cannot open {}: {err}", path.display()));
            return;
        }
    };

    thread::spawn(move || {
        debug!("Position: {position}");

        let (sender, receiver) = mpsc::channel();
        let watcher_config =
            notify::Config::default().with_poll_interval(Duration::from_millis(100));
        let mut watcher = match RecommendedWatcher::new(sender, watcher_config) {
            Ok(watcher) => watcher,
            Err(err) => {
                error!("Failed to create file watcher: {err}");
                status.set_log_failed(format!("Cannot create a file watcher: {err}"));
                return;
            }
        };

        if let Err(err) = watcher.watch(&path, RecursiveMode::NonRecursive) {
            error!("Failed to watch file {}: {}", path.display(), err);
            status.set_log_failed(format!("Cannot watch {}: {err}", path.display()));
            return;
        }
        status.set_log_watching();

        let mut tracker = RewardScreenTracker {
            open_since: None,
            state: screen_state,
            status: status.clone(),
            auto_add,
        };
        loop {
            match receiver.recv() {
                Ok(Err(err)) => {
                    error!("File watcher error for {}: {}", path.display(), err);
                }
                Ok(Ok(event)) => {
                    if !event.kind.is_modify() {
                        continue;
                    }

                    let lines = match read_new_lines(&path, position) {
                        Ok((lines, new_position)) => {
                            position = new_position;
                            lines
                        }
                        Err(err) => {
                            error!("Failed to read {}: {}", path.display(), err);
                            continue;
                        }
                    };

                    let now = Instant::now();
                    let mut triggered = false;
                    for line in &lines {
                        triggered |= tracker.on_line(line, now);
                    }
                    debug!("Log position: {position}");

                    if triggered {
                        info!("Detected, waiting for {capture_delay_ms} ms...");
                        let event_sender = event_sender.clone();
                        // Wait in a separate thread so the watcher keeps reading the log.
                        thread::spawn(move || {
                            sleep(Duration::from_millis(capture_delay_ms));
                            if let Err(err) = event_sender.send(CaptureTrigger::Automatic) {
                                error!("Failed to send event: {err}");
                            }
                        });
                    }
                }
                Err(err) => {
                    error!("File watcher channel closed, stopping log watcher: {err}");
                    status.set_log_failed("The log watcher stopped");
                    break;
                }
            }
        }
    });
}

/// Listens for left clicks anywhere on the screen and reports them to auto add, which uses
/// them to tell which reward was picked. Called once, when auto add is first enabled: the
/// listener cannot be stopped, and it ignores clicks while auto add is off.
///
/// rdev needs an X server (XWayland is enough, as the game runs there). If it cannot listen,
/// auto add selects the best pick instead.
pub(super) fn click_watcher(auto_add: AutoAddState) {
    thread::spawn(move || {
        let mut position = (0.0, 0.0);
        auto_add.set_click_tracking(ClickTracking::Active);
        let listener = auto_add.clone();
        let result = rdev::listen(move |event| match event.event_type {
            rdev::EventType::MouseMove { x, y } => position = (x, y),
            rdev::EventType::ButtonPress(rdev::Button::Left) => {
                listener.click(position.0, position.1, Instant::now());
            }
            _ => {}
        });
        if let Err(err) = result {
            warn!("Cannot listen for clicks, auto add selects the best pick: {err:?}");
            auto_add.set_click_tracking(ClickTracking::Unavailable(format!("{err:?}")));
        }
    });
}

/// Registers the global hotkeys and sends the trigger bound to each one when it is pressed.
///
/// Call this on the thread that runs the UI event loop, and keep the returned manager alive
/// while the loop runs: dropping it unregisters the hotkeys. On Windows a press arrives as a
/// message to a hidden window of the thread that created the manager, so that thread must
/// handle its messages, which the UI event loop does (macOS also needs the main thread).
/// Returns `None` if no hotkey could be registered.
#[must_use = "dropping the manager unregisters the hotkeys"]
pub(super) fn hotkey_watcher(
    hotkeys: Vec<(HotKey, CaptureTrigger)>,
    event_sender: mpsc::Sender<CaptureTrigger>,
) -> Option<GlobalHotKeyManager> {
    debug!("Watching hotkeys: {hotkeys:?}");
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(err) => {
            error!("Failed to create hotkey manager: {err}");
            return None;
        }
    };

    // A hotkey that cannot be registered (e.g. taken by another program) does not stop the
    // others from working.
    let registered: Vec<(u32, CaptureTrigger)> = hotkeys
        .into_iter()
        .filter_map(|(hotkey, trigger)| match manager.register(hotkey) {
            Ok(()) => Some((hotkey.id(), trigger)),
            Err(err) => {
                error!("Failed to register hotkey {hotkey:?}: {err}");
                None
            }
        })
        .collect();
    if registered.is_empty() {
        return None;
    }

    thread::spawn(move || {
        while let Ok(event) = GlobalHotKeyEvent::receiver().recv() {
            debug!("Hotkey event: {event:?}");
            if event.state != HotKeyState::Pressed {
                continue;
            }
            let Some(&(_, trigger)) = registered.iter().find(|(id, _)| *id == event.id) else {
                continue;
            };
            if let Err(err) = event_sender.send(trigger) {
                error!("Failed to send event: {err}");
            }
        }
    });
    Some(manager)
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use crate::ui::state::ScanStage;

    const CREATED: &str = "781.183 Sys [Info]: Created /Lotus/Interface/ProjectionRewardChoice.swf";
    const GOT_REWARDS: &str = "781.586 Script [Info]: ProjectionRewardChoice.lua: Got rewards";
    const COUNTDOWN_DONE: &str =
        "796.587 Script [Info]: ProjectionRewardChoice.lua: Selection countdown done";
    const SHUT_DOWN: &str =
        "796.587 Script [Info]: ProjectionRewardChoice.lua: Relic reward screen shut down";

    impl Default for RewardScreenTracker {
        fn default() -> Self {
            Self {
                open_since: None,
                state: RewardScreenState::default(),
                status: ScanStatus::default(),
                auto_add: AutoAddState::new(true, |_| {}),
            }
        }
    }

    fn triggers(tracker: &mut RewardScreenTracker, lines: &[&str], now: Instant) -> usize {
        lines
            .iter()
            .filter(|line| tracker.on_line(line, now))
            .count()
    }

    #[test]
    fn one_reward_screen_triggers_once() {
        let mut tracker = RewardScreenTracker::default();
        let start = Instant::now();

        assert_eq!(triggers(&mut tracker, &[CREATED], start), 1);
        // The rest of the screen arrives in a late batch, 15 s later.
        let late = start + Duration::from_secs(15);
        assert_eq!(
            triggers(
                &mut tracker,
                &[GOT_REWARDS, COUNTDOWN_DONE, SHUT_DOWN],
                late
            ),
            0
        );

        // The next screen triggers again.
        let next = late + Duration::from_secs(60);
        assert_eq!(triggers(&mut tracker, &[CREATED, GOT_REWARDS], next), 1);
    }

    #[test]
    fn shared_state_follows_the_screen() {
        let mut tracker = RewardScreenTracker::default();
        let state = tracker.state.clone();
        let status = tracker.status.clone();
        let now = Instant::now();
        assert!(!state.is_open());
        assert_eq!(status.view(now).stage, ScanStage::Waiting);

        tracker.on_line(CREATED, now);
        assert!(state.is_open());
        assert_eq!(status.view(now).stage, ScanStage::Screen);

        tracker.on_line(SHUT_DOWN, now);
        assert!(!state.is_open());
        assert_eq!(status.view(now).stage, ScanStage::Waiting);
    }

    #[test]
    fn open_screen_times_out_without_close_line() {
        let mut tracker = RewardScreenTracker::default();
        let start = Instant::now();

        assert!(tracker.on_line(CREATED, start));
        assert!(!tracker.on_line(GOT_REWARDS, start + Duration::from_secs(15)));
        assert!(tracker.on_line(GOT_REWARDS, start + Duration::from_secs(31)));
    }

    #[test]
    fn mission_end_is_passed_to_auto_add() {
        use crate::{
            capture::source::CaptureOrigin,
            ui::{auto_add::RewardScreen, overlay::Reward},
        };

        let mut tracker = RewardScreenTracker::default();
        let auto_add = tracker.auto_add.clone();
        let now = Instant::now();
        let reward = Reward {
            name: "Afuris Prime Barrel".to_string(),
            item_name: "Afuris Prime Barrel".to_string(),
            ownership: None,
            platinum: 0.0,
            ducats: 0,
            is_best: true,
            set_info: String::new(),
            slot: 0,
        };
        let screen = RewardScreen {
            origin: CaptureOrigin::default(),
            width: 1920,
            height: 1080,
            slot_count: 4,
            ui_scaling: 1.0,
        };

        tracker.on_line(CREATED, now);
        auto_add.record(vec![reward], screen, now);
        tracker.on_line(SHUT_DOWN, now);
        // The screen closed: a click on the first card no longer counts.
        auto_add.click(597.0, 300.0, now);
        assert_eq!(
            auto_add.entries()[0].selection,
            crate::ui::auto_add::Selection::Pick
        );

        assert!(!auto_add.take_pending_show());
        assert!(!tracker.on_line("1015.200 Net [Info]: MatchingService::EndSession", now));
        assert!(auto_add.take_pending_show());
    }

    #[test]
    fn unrelated_lines_do_not_trigger() {
        let mut tracker = RewardScreenTracker::default();
        let now = Instant::now();
        assert!(!tracker.on_line(
            "781.179 Sys [Info]: Created /Lotus/Interface/ProjectionsCountdown.swf",
            now
        ));
        assert!(!tracker.on_line(COUNTDOWN_DONE, now));
        assert!(tracker.open_since.is_none());
    }

    fn temp_log() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "wfinfo-rs-triggers-test-{}-{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("EE.log")
    }

    fn append(path: &Path, text: &str) {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn reads_only_complete_lines() {
        let path = temp_log();
        append(&path, "first\r\nsecond\nthi");

        let (lines, position) = read_new_lines(&path, 0).unwrap();
        assert_eq!(lines, ["first", "second"]);
        assert_eq!(position, "first\r\nsecond\n".len() as u64);

        // The partial line is completed by a later write.
        append(&path, "rd\nfourth\n");
        let (lines, position) = read_new_lines(&path, position).unwrap();
        assert_eq!(lines, ["third", "fourth"]);
        assert_eq!(position, fs::metadata(&path).unwrap().len());

        let (lines, same_position) = read_new_lines(&path, position).unwrap();
        assert!(lines.is_empty());
        assert_eq!(same_position, position);
    }

    #[test]
    fn truncated_log_is_read_from_start() {
        let path = temp_log();
        append(&path, "old line one\nold line two\n");
        let (_, position) = read_new_lines(&path, 0).unwrap();

        fs::write(&path, "new\n").unwrap();
        let (lines, new_position) = read_new_lines(&path, position).unwrap();
        assert_eq!(lines, ["new"]);
        assert_eq!(new_position, 4);
    }
}
