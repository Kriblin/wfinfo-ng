use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use log::{info, warn};
use serde::{Deserialize, Serialize};

mod cli;

pub use cli::{Args, Command};

/// Name of the directories this app keeps its files in, under the user's config, data and
/// cache directories.
pub const APP_DIR_NAME: &str = "wfinfo-rs";

/// Name of those directories before the project was renamed from wfinfo-ng (up to 0.4).
const LEGACY_APP_DIR_NAME: &str = "wfinfo-ng";

/// This app's directory under `base`, such as `~/.config/wfinfo-rs`.
///
/// When only the directory of the old name exists, it is renamed first, so that the config,
/// inventory and cache carry over from wfinfo-ng.
pub fn app_dir(base: &Path) -> PathBuf {
    let dir = base.join(APP_DIR_NAME);
    let legacy = base.join(LEGACY_APP_DIR_NAME);
    if !dir.exists() && legacy.is_dir() {
        match fs::rename(&legacy, &dir) {
            Ok(()) => info!("Moved {} to {}", legacy.display(), dir.display()),
            Err(err) => warn!(
                "Failed to move {} to {}: {err}",
                legacy.display(),
                dir.display()
            ),
        }
    }
    dir
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum CaptureMode {
    #[default]
    Window,
    Monitor,
}

/// Configuration for WFinfo-rs
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    /// Path to the `EE.log` file located in the game installation directory
    ///
    /// Most likely located at `~/.local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log`
    pub game_log_file_path: Option<PathBuf>,

    /// Warframe Window Name
    ///
    /// Some systems may require the window name to be specified (e.g. when using gamescope)
    pub window_name: String,

    /// Hotkey for manual detection
    pub hotkey: String,

    /// Hotkey for Snap-it (values of the prime parts on the inventory screen)
    #[serde(default = "default_snapit_hotkey")]
    pub snapit_hotkey: String,

    /// Delay in milliseconds after detection before capturing the screen
    pub capture_delay_ms: u64,

    /// Path to the prices.json file
    pub prices_file_path: Option<PathBuf>,

    /// Path to the filtered_items.json file
    pub items_file_path: Option<PathBuf>,

    /// Path to the inventory.json file (owned prime parts and mastered sets)
    #[serde(default)]
    pub inventory_file_path: Option<PathBuf>,

    /// Log level (error, warn, info, debug, trace, off)
    pub log_level: String,

    /// Whether to show log timestamps
    pub log_timestamps: bool,

    /// Whether to save screenshots for testing
    pub save_screenshots: bool,

    /// Capture mode (Window or Monitor)
    #[serde(default)]
    pub capture_mode: CaptureMode,

    /// Platform whose warframe.market prices are shown
    #[serde(default)]
    pub market_platform: MarketPlatform,

    /// Whether warframe.market prices include crossplay orders from other platforms
    #[serde(default)]
    pub market_crossplay: bool,

    /// Whether the rewards of each relic are queued so the picked one can be added to the
    /// inventory (WFinfo's "Auto Add")
    #[serde(default)]
    pub auto_add: bool,
}

/// A warframe.market platform. Serialized as the value of the API's `Platform` header.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MarketPlatform {
    #[default]
    Pc,
    Ps4,
    Xbox,
    Switch,
    Mobile,
}

impl MarketPlatform {
    pub const ALL: [MarketPlatform; 5] = [
        MarketPlatform::Pc,
        MarketPlatform::Ps4,
        MarketPlatform::Xbox,
        MarketPlatform::Switch,
        MarketPlatform::Mobile,
    ];

    /// The value of the `Platform` header.
    pub fn api_value(self) -> &'static str {
        match self {
            MarketPlatform::Pc => "pc",
            MarketPlatform::Ps4 => "ps4",
            MarketPlatform::Xbox => "xbox",
            MarketPlatform::Switch => "switch",
            MarketPlatform::Mobile => "mobile",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MarketPlatform::Pc => "PC",
            MarketPlatform::Ps4 => "PlayStation",
            MarketPlatform::Xbox => "Xbox",
            MarketPlatform::Switch => "Switch",
            MarketPlatform::Mobile => "Mobile",
        }
    }
}

fn default_snapit_hotkey() -> String {
    "shift+F12".to_string()
}

impl Default for Config {
    fn default() -> Self {
        let default_log_path = dirs::home_dir()
            .map(|home| {
                home.join(".local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log")
            });

        Self {
            game_log_file_path: default_log_path,
            window_name: "Warframe".to_string(),
            hotkey: "F12".to_string(),
            snapit_hotkey: default_snapit_hotkey(),
            capture_delay_ms: 1500,
            prices_file_path: None,
            items_file_path: None,
            inventory_file_path: None,
            log_level: "info".to_string(),
            log_timestamps: false,
            save_screenshots: false,
            capture_mode: CaptureMode::Window,
            market_platform: MarketPlatform::Pc,
            market_crossplay: false,
            auto_add: false,
        }
    }
}

impl Config {
    /// Load configuration from the default config file path
    pub fn load() -> Result<Self> {
        let config_path = Self::get_config_file_path()?;
        Self::load_from_file(&config_path)
    }

    /// Load configuration from the specified file path
    pub fn load_from_file(path: &Path) -> Result<Self> {
        if !path.exists() {
            info!(
                "Config file not found at {}, creating default config",
                path.display()
            );
            let config = Self::default();
            config.save_to_file(path)?;
            return Ok(config);
        }

        let mut file = File::open(path)
            .with_context(|| format!("Failed to open config file: {}", path.display()))?;
        let mut contents = String::new();
        file.read_to_string(&mut contents)
            .with_context(|| format!("Failed to read config file: {}", path.display()))?;

        let config: Self = toml::from_str(&contents)
            .with_context(|| format!("Failed to parse config file: {}", path.display()))?;

        Ok(config)
    }

    /// Save configuration to the default config file path
    pub fn save(&self) -> Result<()> {
        let config_path = Self::get_config_file_path()?;
        self.save_to_file(&config_path)
    }

    /// Save configuration to the specified file path
    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        // Create parent directories if they don't exist
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create config directory: {}", parent.display())
            })?;
        }

        let contents = toml::to_string(self).context("Failed to serialize config to TOML")?;

        let mut file = File::create(path)
            .with_context(|| format!("Failed to create config file: {}", path.display()))?;
        file.write_all(contents.as_bytes())
            .with_context(|| format!("Failed to write config file: {}", path.display()))?;

        Ok(())
    }

    /// The config file to use: the one passed with `--config-file`, or the default path.
    ///
    /// A passed file must exist, so a mistyped path is reported instead of starting with a fresh
    /// default config written to it. Only the default file is created on first run.
    pub fn resolve_file_path(passed: Option<&Path>) -> Result<PathBuf> {
        match passed {
            Some(path) if path.is_file() => Ok(path.to_path_buf()),
            Some(path) => bail!("Config file not found: {}", path.display()),
            None => Self::get_config_file_path(),
        }
    }

    /// Get the default config file path
    pub fn get_config_file_path() -> Result<PathBuf> {
        let config_dir = app_dir(
            &dirs::config_dir()
                .ok_or_else(|| anyhow::anyhow!("Could not determine config directory"))?,
        );

        Ok(config_dir.join("config.toml"))
    }

    /// Update configuration with command-line arguments
    pub fn update_from_args(&mut self, args: &Args) {
        if let Some(ref path) = args.game_log_file_path {
            self.game_log_file_path = Some(path.clone());
        }

        if let Some(ref name) = args.window_name {
            self.window_name = name.clone();
        }

        if let Some(ref hotkey) = args.hotkey {
            self.hotkey = hotkey.clone();
        }

        if let Some(ref hotkey) = args.snapit_hotkey {
            self.snapit_hotkey = hotkey.clone();
        }

        if let Some(delay) = args.capture_delay_ms {
            self.capture_delay_ms = delay;
        }

        if let Some(ref level) = args.log_level {
            self.log_level = level.clone();
        }

        if let Some(timestamps) = args.log_timestamps {
            self.log_timestamps = timestamps;
        }
    }

    /// Validate the configuration
    pub fn validate(&self) -> Result<()> {
        // Validate hotkey
        if let Err(err) = global_hotkey::hotkey::HotKey::from_str(&self.hotkey) {
            return Err(anyhow::anyhow!("Invalid hotkey '{}': {}", self.hotkey, err));
        }
        if let Err(err) = global_hotkey::hotkey::HotKey::from_str(&self.snapit_hotkey) {
            return Err(anyhow::anyhow!(
                "Invalid Snap-it hotkey '{}': {}",
                self.snapit_hotkey,
                err
            ));
        }
        if self.hotkey.eq_ignore_ascii_case(&self.snapit_hotkey) {
            return Err(anyhow::anyhow!(
                "The detection and Snap-it hotkeys must differ (both are '{}')",
                self.hotkey
            ));
        }

        // Validate log level
        match self.log_level.as_str() {
            "error" | "warn" | "info" | "debug" | "trace" | "off" => {}
            _ => return Err(anyhow::anyhow!("Invalid log level: {}", self.log_level)),
        }

        // Validate game log file path if specified
        if let Some(ref path) = self.game_log_file_path
            && !path.exists()
        {
            warn!("Game log file not found at {}", path.display());
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn without_log_file() -> Config {
        Config {
            game_log_file_path: None,
            ..Config::default()
        }
    }

    #[test]
    fn default_hotkeys_are_valid() {
        let config = without_log_file();
        assert_eq!(config.snapit_hotkey, "shift+F12");
        config.validate().expect("default config should be valid");
    }

    #[test]
    fn hotkeys_must_differ() {
        let config = Config {
            snapit_hotkey: "f12".to_string(),
            ..without_log_file()
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn invalid_snapit_hotkey_is_rejected() {
        let config = Config {
            snapit_hotkey: "shift+NoSuchKey".to_string(),
            ..without_log_file()
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn old_config_without_snapit_hotkey_loads() {
        let mut old = toml::to_string(&without_log_file()).unwrap();
        old = old
            .lines()
            .filter(|line| !line.starts_with("snapit_hotkey"))
            .collect::<Vec<_>>()
            .join("\n");
        let config: Config = toml::from_str(&old).expect("old config should load");
        assert_eq!(config.snapit_hotkey, "shift+F12");
    }

    #[test]
    fn auto_add_defaults_to_off_and_round_trips() {
        let old = toml::to_string(&without_log_file())
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("auto_add"))
            .collect::<Vec<_>>()
            .join("\n");
        let config: Config = toml::from_str(&old).expect("old config should load");
        assert!(!config.auto_add);

        let config = Config {
            auto_add: true,
            ..without_log_file()
        };
        let loaded: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert!(loaded.auto_add);
    }

    #[test]
    fn market_platform_round_trips_and_defaults_to_pc() {
        let old = toml::to_string(&without_log_file())
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("market_"))
            .collect::<Vec<_>>()
            .join("\n");
        let config: Config = toml::from_str(&old).expect("old config should load");
        assert_eq!(config.market_platform, MarketPlatform::Pc);
        assert!(!config.market_crossplay);

        let config = Config {
            market_platform: MarketPlatform::Ps4,
            market_crossplay: true,
            ..without_log_file()
        };
        let saved = toml::to_string(&config).unwrap();
        assert!(saved.contains("market_platform = \"ps4\""));
        let loaded: Config = toml::from_str(&saved).unwrap();
        assert_eq!(loaded.market_platform, MarketPlatform::Ps4);
        assert!(loaded.market_crossplay);
    }

    fn temp_base(name: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "wfinfo-rs-config-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn passed_config_file_must_exist() {
        let base = temp_base("passed");
        let existing = base.join("config.toml");
        fs::write(&existing, "").unwrap();
        let missing = base.join("confg.toml");

        assert_eq!(
            Config::resolve_file_path(Some(&existing)).unwrap(),
            existing
        );
        assert!(Config::resolve_file_path(Some(&missing)).is_err());
        assert!(!missing.exists());
        assert_eq!(
            Config::resolve_file_path(None).unwrap(),
            Config::get_config_file_path().unwrap()
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn app_dir_moves_the_legacy_directory() {
        let base = temp_base("legacy");
        fs::create_dir(base.join(LEGACY_APP_DIR_NAME)).unwrap();
        fs::write(base.join(LEGACY_APP_DIR_NAME).join("config.toml"), "x").unwrap();

        let dir = app_dir(&base);

        assert_eq!(dir, base.join(APP_DIR_NAME));
        assert_eq!(fs::read_to_string(dir.join("config.toml")).unwrap(), "x");
        assert!(!base.join(LEGACY_APP_DIR_NAME).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn app_dir_keeps_an_existing_directory() {
        let base = temp_base("existing");
        fs::create_dir(base.join(APP_DIR_NAME)).unwrap();
        fs::create_dir(base.join(LEGACY_APP_DIR_NAME)).unwrap();

        let dir = app_dir(&base);

        assert_eq!(dir, base.join(APP_DIR_NAME));
        assert!(base.join(LEGACY_APP_DIR_NAME).exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
