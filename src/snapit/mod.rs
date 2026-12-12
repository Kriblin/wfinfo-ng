//! Snap-it: values for the items on the inventory screen.
//!
//! The idea comes from WFinfo: one screenshot of the inventory, and every prime part on it gets
//! its value. The screenshot is filtered to the item name color, read with Tesseract word by
//! word, grouped into tile names, and matched against the prime parts of the database.

pub mod layout;
pub mod ocr;

use image::DynamicImage;
use log::debug;

use crate::{
    database::Database,
    error::Result,
    error::ThemeError,
    ocr::{Word, normalize_string},
    theme::Theme,
};

use layout::{Rect, count_corner, find_count, find_names};

/// A prime part recognized on the inventory screen.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapItem {
    /// Canonical part name, e.g. "Sagek Prime Barrel".
    pub item_name: String,
    /// Set the part belongs to, e.g. "Sagek Prime Set".
    pub set_name: String,
    /// Number of this part shown on the tile.
    pub count: u32,
    /// Where the name is, in screenshot pixels.
    pub rect: Rect,
    pub platinum: f32,
    pub ducats: usize,
}

/// Everything recognized on one inventory screenshot.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapResult {
    pub items: Vec<SnapItem>,
    /// UI theme the screenshot was read with.
    pub theme: Theme,
    /// Size of the screenshot in pixels.
    pub image_width: u32,
    pub image_height: u32,
}

/// Whether a tile name ends with a rank such as "[30]". Brackets alone are no evidence: OCR
/// often reads them from item art.
fn has_rank(text: &str) -> bool {
    text.split('[')
        .skip(1)
        .any(|after| after.starts_with(|c: char| c.is_ascii_digit()))
}

/// Removes ranks such as "[30]" from tile names.
fn strip_brackets(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => result.push(c),
            _ => {}
        }
    }
    result
}

/// Matches tile names against the database and reads the count of each part.
///
/// `read_count` reads the top-left corner of a tile on its own. It is tried first: the check
/// mark and item art are removed from the corner, which makes it more reliable than the words
/// of the whole screen, where icons and art sometimes change a digit. The words are the
/// fallback when the corner cannot be read.
pub fn recognize_items(
    words: &[Word],
    image_height: u32,
    database: &Database,
    mut read_count: impl FnMut(Rect) -> Option<u32>,
) -> Vec<SnapItem> {
    let mut items: Vec<SnapItem> = Vec::new();
    for name in find_names(words, image_height) {
        // Built items show their rank ("Ash Prime [30]"); parts never do.
        if has_rank(&name.text) {
            debug!("Snap-it: skipping built item {:?}", name.text);
            continue;
        }
        let needle = normalize_string(&strip_brackets(&name.text));
        let Some((set, part)) = database.find_part(&needle) else {
            debug!("Snap-it: no part for {:?}", name.text);
            continue;
        };
        debug!("Snap-it: {:?} -> {}", name.text, part.name);
        items.push(SnapItem {
            item_name: part.name.clone(),
            set_name: set.name.clone(),
            count: read_count(count_corner(&name, image_height))
                .or_else(|| find_count(words, &name, image_height))
                .unwrap_or(1),
            rect: name.rect,
            platinum: part.platinum,
            ducats: part.ducats,
        });
    }
    sort_in_screen_order(&mut items);
    items
}

/// Sorts items the way the tiles are on the screen: row by row, left to right.
///
/// Names are aligned at the bottom of their tiles; a two-line name starts higher than a
/// one-line name in the same row. Rows are therefore told apart by the bottom edge, with a
/// tolerance for descenders.
fn sort_in_screen_order(items: &mut [SnapItem]) {
    items.sort_by_key(|item| item.rect.bottom);
    let mut row = 0;
    let mut row_bottom = None;
    let mut rows = Vec::with_capacity(items.len());
    for item in items.iter() {
        let tolerance = item.rect.height().max(1);
        if row_bottom.is_some_and(|bottom: i32| item.rect.bottom - bottom > tolerance) {
            row += 1;
        }
        if row_bottom.is_none_or(|bottom| item.rect.bottom - bottom > tolerance) {
            row_bottom = Some(item.rect.bottom);
        }
        rows.push(row);
    }
    let mut keyed: Vec<(usize, SnapItem)> = rows.into_iter().zip(items.iter().cloned()).collect();
    keyed.sort_by_key(|(row, item)| (*row, item.rect.left));
    for (slot, (_, item)) in items.iter_mut().zip(keyed) {
        *slot = item;
    }
}

/// Runs Snap-it on an inventory screenshot. The theme is detected from the screen header.
pub fn snap(image: &DynamicImage, database: &Database) -> Result<SnapResult> {
    let theme = ocr::detect_inventory_theme(image).ok_or_else(|| {
        ThemeError::DetectionError("No theme colored text on the inventory screen".to_string())
    })?;
    snap_with_theme(image, theme, database)
}

/// Runs Snap-it on an inventory screenshot with a known theme.
pub fn snap_with_theme(
    image: &DynamicImage,
    theme: Theme,
    database: &Database,
) -> Result<SnapResult> {
    let words = ocr::read_words(image, &theme)?;
    debug!("Snap-it: {} words with theme {theme:?}", words.len());
    let read_count = |area: Rect| match ocr::read_count(image, &theme, area) {
        Ok(count) => count,
        Err(err) => {
            debug!("Snap-it: failed to read count at {area:?}: {err}");
            None
        }
    };
    Ok(SnapResult {
        items: recognize_items(&words, image.height(), database, read_count),
        theme,
        image_width: image.width(),
        image_height: image.height(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item_at(name: &str, left: i32, top: i32, bottom: i32) -> SnapItem {
        SnapItem {
            item_name: name.to_string(),
            set_name: String::new(),
            count: 1,
            rect: Rect {
                left,
                top,
                right: left + 130,
                bottom,
            },
            platinum: 0.0,
            ducats: 0,
        }
    }

    #[test]
    fn items_are_in_screen_order() {
        let mut items = vec![
            // Second row.
            item_at("D", 100, 787, 830),
            // First row: a two-line name, a one-line name, and one with a descender.
            item_at("C", 500, 365, 386),
            item_at("B", 300, 343, 381),
            item_at("A", 100, 365, 381),
        ];
        sort_in_screen_order(&mut items);
        let names: Vec<_> = items.iter().map(|item| item.item_name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C", "D"]);
    }

    #[test]
    fn detects_ranks() {
        assert!(has_rank("Ash Prime [30]"));
        assert!(has_rank("Dethcube Prime [30"));
        assert!(!has_rank("Akarius P\\I'il;’](} Link"));
        assert!(!has_rank("Akjagal Pr‘i]m Link"));
    }

    #[test]
    fn strips_ranks() {
        assert_eq!(strip_brackets("Ash Prime [30]"), "Ash Prime ");
        assert_eq!(strip_brackets("Dethcube Prime [30"), "Dethcube Prime ");
        assert_eq!(
            strip_brackets("Sagek Prime Blueprint"),
            "Sagek Prime Blueprint"
        );
    }

    /// Runs Snap-it on every screenshot in `test-images/snapit/` and compares the result with
    /// the checked `labels.json`. Skipped while there are no labels.
    #[test]
    fn snapit_images_match_labels() {
        use std::collections::BTreeMap;

        use crate::capture::labels::{LABELS_FILE_NAME, SNAPIT_TEST_IMAGES_DIR, SnapLabel};
        use indexmap::IndexMap;

        let dir = std::path::Path::new(SNAPIT_TEST_IMAGES_DIR);
        let Ok(content) = std::fs::read_to_string(dir.join(LABELS_FILE_NAME)) else {
            eprintln!("Skipping: no {SNAPIT_TEST_IMAGES_DIR}/{LABELS_FILE_NAME}");
            return;
        };
        let labels: IndexMap<String, SnapLabel> =
            serde_json::from_str(&content).expect("labels.json should be in the Snap-it format");
        let db = Database::load_test_data().expect("Failed to load database");

        let (mut expected_total, mut found_correct, mut found_wrong) = (0, 0, 0);
        for (file_name, label) in labels {
            let path = dir.join(&file_name);
            let bytes = std::fs::read(&path).expect("labelled image should exist");
            assert!(
                !bytes.starts_with(b"version https://git-lfs"),
                "{} is a Git LFS pointer. Run `git lfs pull`.",
                path.display()
            );
            let image = image::load_from_memory(&bytes).expect("image should decode");
            let result = snap(&image, &db).expect("Snap-it should run");
            assert_eq!(result.theme, label.theme, "{file_name}: theme");

            let mut expected: BTreeMap<(String, u32), usize> = BTreeMap::new();
            for item in &label.items {
                *expected.entry((item.name.clone(), item.count)).or_default() += 1;
            }
            expected_total += label.items.len();
            for item in &result.items {
                let key = (item.item_name.clone(), item.count);
                match expected.get_mut(&key).filter(|left| **left > 0) {
                    Some(left) => {
                        *left -= 1;
                        found_correct += 1;
                    }
                    None => {
                        eprintln!("{file_name}: unexpected {key:?}");
                        found_wrong += 1;
                    }
                }
            }
            for ((name, count), left) in expected {
                if left > 0 {
                    eprintln!("{file_name}: missed {left} x ({name}, {count})");
                }
            }
        }

        // Most labelled parts found, and at most one wrong result per ten expected parts.
        // Tesseract versions differ in a few words on these screenshots (5.5.0 in CI finds two
        // parts fewer than 5.5.5), so the bar leaves room for that and catches regressions.
        let recall = found_correct as f32 / expected_total.max(1) as f32;
        assert!(
            recall >= 0.85,
            "found {found_correct} of {expected_total} parts"
        );
        assert!(
            found_wrong * 10 <= expected_total.max(1),
            "{found_wrong} wrong results for {expected_total} parts"
        );
    }
}
