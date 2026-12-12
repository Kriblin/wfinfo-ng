use std::{error::Error, fs, path::Path};

use image::DynamicImage;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{snapit::SnapResult, theme::Theme};

/// Expected OCR result of a reward screenshot in `test-images/`.
#[derive(Serialize, Deserialize)]
pub struct Label {
    pub theme: Theme,
    pub items: Vec<String>,
}

/// Expected Snap-it result of an inventory screenshot in `test-images/snapit/`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SnapLabel {
    pub theme: Theme,
    pub items: Vec<SnapLabelItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapLabelItem {
    pub name: String,
    pub count: u32,
}

impl From<&SnapResult> for SnapLabel {
    fn from(result: &SnapResult) -> Self {
        Self {
            theme: result.theme.clone(),
            items: result
                .items
                .iter()
                .map(|item| SnapLabelItem {
                    name: item.item_name.clone(),
                    count: item.count,
                })
                .collect(),
        }
    }
}

pub const SNAPIT_TEST_IMAGES_DIR: &str = "test-images/snapit";
pub const LABELS_FILE_NAME: &str = "labels.json";

/// Saves a reward screenshot and its OCR result for use as test data.
pub fn save_screenshot_and_label(
    image: &DynamicImage,
    theme: &Theme,
    items: &[String],
) -> Result<(), Box<dyn Error>> {
    save_labeled_screenshot(
        Path::new("test-images"),
        "FullScreenShot",
        image,
        Label {
            theme: theme.clone(),
            items: items.to_vec(),
        },
    )
}

/// Saves an inventory screenshot and its Snap-it result for use as test data.
pub fn save_snapit_screenshot(
    image: &DynamicImage,
    result: &SnapResult,
) -> Result<(), Box<dyn Error>> {
    save_labeled_screenshot(
        Path::new(SNAPIT_TEST_IMAGES_DIR),
        "SnapIt",
        image,
        SnapLabel::from(result),
    )
}

/// Saves `image` as `<prefix><timestamp>.png` in `dir` and records `label` for it in
/// `dir/labels.json`.
fn save_labeled_screenshot<L: Serialize + DeserializeOwned>(
    dir: &Path,
    prefix: &str,
    image: &DynamicImage,
    label: L,
) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(dir)?;

    let timestamp = chrono::Local::now()
        .format("%Y-%m-%d %H-%M-%S%f")
        .to_string();
    let filename = format!("{prefix}{timestamp}.png");
    image.save(dir.join(&filename))?;

    update_labels(&dir.join(LABELS_FILE_NAME), [(filename, label)])
}

/// Adds or replaces entries in a labels file. A file in another format is replaced.
pub fn update_labels<L: Serialize + DeserializeOwned>(
    labels_path: &Path,
    entries: impl IntoIterator<Item = (String, L)>,
) -> Result<(), Box<dyn Error>> {
    let mut labels: IndexMap<String, L> = fs::read_to_string(labels_path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default();
    labels.extend(entries);
    fs::write(labels_path, serde_json::to_string_pretty(&labels)?)?;
    Ok(())
}
