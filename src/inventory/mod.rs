//! Tracking of owned prime parts and mastered sets.
//!
//! The inventory is keyed by canonical part names (as in [`SetPart::name`]) and set names
//! (as in [`PrimeSet::name`]), so it is independent of how a part is spelled on the reward screen.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow};
use log::warn;
use serde::{Deserialize, Serialize};

use crate::{
    config::{Config, app_dir},
    database::{Database, PrimeSet, SetPart, cache::temp_file_path},
};

pub const INVENTORY_FILE_NAME: &str = "inventory.json";
const CURRENT_VERSION: u32 = 1;

fn current_version() -> u32 {
    CURRENT_VERSION
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inventory {
    #[serde(default = "current_version")]
    version: u32,
    /// Owned count per part name. Parts with a count of zero are not stored.
    #[serde(default)]
    owned: BTreeMap<String, u32>,
    /// Names of mastered sets.
    #[serde(default)]
    mastered: BTreeSet<String>,
}

impl Default for Inventory {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            owned: BTreeMap::new(),
            mastered: BTreeSet::new(),
        }
    }
}

/// How a single part relates to the inventory.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Ownership {
    pub owned: u32,
    pub required: u32,
    pub set_mastered: bool,
}

impl Ownership {
    /// The part is still missing for a set that has not been mastered yet.
    pub fn is_needed(&self) -> bool {
        !self.set_mastered && self.owned < self.required
    }
}

impl Inventory {
    pub fn owned(&self, part: &str) -> u32 {
        self.owned.get(part).copied().unwrap_or(0)
    }

    pub fn set_owned(&mut self, part: &str, count: u32) {
        if count == 0 {
            self.owned.remove(part);
        } else {
            self.owned.insert(part.to_string(), count);
        }
    }

    /// Changes the owned count of a part by `delta`, clamping at zero.
    pub fn adjust(&mut self, part: &str, delta: i64) {
        let count = (i64::from(self.owned(part)) + delta).clamp(0, i64::from(u32::MAX));
        self.set_owned(part, count as u32);
    }

    pub fn is_mastered(&self, set: &str) -> bool {
        self.mastered.contains(set)
    }

    pub fn set_mastered(&mut self, set: &str, mastered: bool) {
        if mastered {
            self.mastered.insert(set.to_string());
        } else {
            self.mastered.remove(set);
        }
    }

    /// Ownership of a part, or `None` if the part does not belong to a prime set.
    pub fn ownership(&self, database: &Database, part: &str) -> Option<Ownership> {
        let (set, set_part) = database.set_for_part(part)?;
        Some(Ownership {
            owned: self.owned(&set_part.name),
            required: set_part.required,
            set_mastered: self.is_mastered(&set.name),
        })
    }

    /// Whether `part` is owned in the quantity its set requires.
    pub fn part_complete(&self, part: &SetPart) -> bool {
        self.owned(&part.name) >= part.required
    }

    /// Number of parts of `set` that are owned in the required quantity, and the number of parts.
    pub fn set_progress(&self, set: &PrimeSet) -> (usize, usize) {
        let complete = set
            .parts
            .iter()
            .filter(|part| self.part_complete(part))
            .count();
        (complete, set.parts.len())
    }

    /// Total platinum and ducat value of all owned parts.
    pub fn owned_value(&self, database: &Database) -> (f32, usize) {
        self.owned
            .iter()
            .filter_map(|(name, &count)| {
                let (_, part) = database.set_for_part(name)?;
                Some((part.platinum * count as f32, part.ducats * count as usize))
            })
            .fold((0.0, 0), |(plat, ducats), (p, d)| (plat + p, ducats + d))
    }

    /// Loads the inventory from `path`.
    ///
    /// A missing file gives an empty inventory. A file that cannot be parsed is moved aside to
    /// `<name>.<timestamp>.bak` so it is never overwritten, and an empty inventory is returned.
    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("Failed to read inventory {}", path.display()));
            }
        };

        match serde_json::from_str(&text) {
            Ok(inventory) => Ok(inventory),
            Err(err) => {
                let backup = backup_path(path);
                fs::rename(path, &backup).with_context(|| {
                    format!(
                        "Inventory {} is invalid ({err}) and could not be moved to {}",
                        path.display(),
                        backup.display()
                    )
                })?;
                warn!(
                    "Inventory {} is invalid ({err}); moved it to {} and started empty",
                    path.display(),
                    backup.display()
                );
                Ok(Self::default())
            }
        }
    }

    /// Writes the inventory to `path` atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create inventory directory {}", parent.display())
            })?;
        }

        let temp_path = temp_file_path(path);
        let result = (|| -> Result<()> {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp_path)
                .with_context(|| format!("Failed to create {}", temp_path.display()))?;
            let mut writer = BufWriter::new(file);
            serde_json::to_writer_pretty(&mut writer, self)
                .with_context(|| format!("Failed to write {}", temp_path.display()))?;
            writer
                .flush()
                .with_context(|| format!("Failed to flush {}", temp_path.display()))?;
            drop(writer);
            fs::rename(&temp_path, path)
                .with_context(|| format!("Failed to replace inventory {}", path.display()))
        })();

        if result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        result
    }
}

/// The configured inventory path, or `inventory.json` in the user's data directory.
pub fn inventory_path(config: &Config) -> Result<PathBuf> {
    if let Some(path) = &config.inventory_file_path {
        return Ok(path.clone());
    }
    dirs::data_dir()
        .ok_or_else(|| anyhow!("Could not determine data directory"))
        .map(|dir| app_dir(&dir).join(INVENTORY_FILE_NAME))
}

fn backup_path(path: &Path) -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(INVENTORY_FILE_NAME);
    path.with_file_name(format!("{file_name}.{secs}.bak"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "wfinfo-rs-inventory-test-{}-{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).expect("failed to create temp dir");
        dir
    }

    #[test]
    fn adjust_saturates_and_removes_zero_counts() {
        let mut inventory = Inventory::default();
        inventory.adjust("Afuris Prime Barrel", 2);
        assert_eq!(inventory.owned("Afuris Prime Barrel"), 2);

        inventory.adjust("Afuris Prime Barrel", -5);
        assert_eq!(inventory.owned("Afuris Prime Barrel"), 0);
        assert!(inventory.owned.is_empty());

        inventory.set_owned("Afuris Prime Link", 1);
        inventory.set_owned("Afuris Prime Link", 0);
        assert!(inventory.owned.is_empty());
    }

    #[test]
    fn mastered_toggles() {
        let mut inventory = Inventory::default();
        inventory.set_mastered("Afuris Prime Set", true);
        assert!(inventory.is_mastered("Afuris Prime Set"));
        inventory.set_mastered("Afuris Prime Set", false);
        assert!(!inventory.is_mastered("Afuris Prime Set"));
    }

    #[test]
    fn ownership_reports_needed_parts() {
        let db = Database::load_test_data().expect("Failed to load database");
        let mut inventory = Inventory::default();

        let ownership = inventory
            .ownership(&db, "Afuris Prime Barrel")
            .expect("part belongs to a set");
        assert_eq!(
            ownership,
            Ownership {
                owned: 0,
                required: 2,
                set_mastered: false
            }
        );
        assert!(ownership.is_needed());

        inventory.adjust("Afuris Prime Barrel", 2);
        let ownership = inventory.ownership(&db, "Afuris Prime Barrel").unwrap();
        assert!(!ownership.is_needed());

        inventory.set_owned("Afuris Prime Barrel", 0);
        inventory.set_mastered("Afuris Prime Set", true);
        let ownership = inventory.ownership(&db, "Afuris Prime Barrel").unwrap();
        assert!(ownership.set_mastered);
        assert!(!ownership.is_needed());

        assert!(inventory.ownership(&db, "Forma Blueprint").is_none());
    }

    #[test]
    fn set_progress_and_value() {
        let db = Database::load_test_data().expect("Failed to load database");
        let (set, barrel) = db.set_for_part("Afuris Prime Barrel").unwrap();
        let mut inventory = Inventory::default();

        inventory.set_owned("Afuris Prime Barrel", 1);
        inventory.set_owned("Afuris Prime Link", 1);
        assert_eq!(inventory.set_progress(set), (1, 4));

        let (_, link) = db.set_for_part("Afuris Prime Link").unwrap();
        let (plat, ducats) = inventory.owned_value(&db);
        assert!((plat - (barrel.platinum + link.platinum)).abs() < 0.001);
        assert_eq!(ducats, barrel.ducats + link.ducats);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = unique_temp_dir();
        let path = dir.join("nested").join(INVENTORY_FILE_NAME);

        let mut inventory = Inventory::default();
        inventory.set_owned("Afuris Prime Barrel", 2);
        inventory.set_mastered("Titania Prime Set", true);
        inventory.save(&path).expect("save");

        assert_eq!(Inventory::load(&path).expect("load"), inventory);
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() != INVENTORY_FILE_NAME)
            .collect();
        assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");
    }

    #[test]
    fn missing_file_loads_empty() {
        let dir = unique_temp_dir();
        let inventory = Inventory::load(&dir.join(INVENTORY_FILE_NAME)).expect("load");
        assert_eq!(inventory, Inventory::default());
    }

    #[test]
    fn corrupt_file_is_backed_up() {
        let dir = unique_temp_dir();
        let path = dir.join(INVENTORY_FILE_NAME);
        fs::write(&path, "not json").unwrap();

        let inventory = Inventory::load(&path).expect("load");
        assert_eq!(inventory, Inventory::default());
        assert!(!path.exists());

        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(".bak"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(backups[0].path()).unwrap(), "not json");
    }
}
