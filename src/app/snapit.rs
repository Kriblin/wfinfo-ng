//! Developer tool: runs Snap-it on inventory screenshots.
//!
//! `snapit [--write-labels] <image>...` prints the recognized parts. With `--write-labels`, the
//! results are also written to `labels.json` next to each image, to be checked by hand and then
//! used as test data.

use std::path::Path;

use anyhow::{Context, bail};

use crate::{
    capture::labels::{LABELS_FILE_NAME, SnapLabel, update_labels},
    config::Config,
    database::{Database, cache::ensure_database_files},
    snapit::snap,
};

/// Runs the inventory screen recognition on the images given as arguments (development tool);
/// with `--write-labels` it saves the results as the expected labels.
///
/// # Errors
///
/// Returns an error if no image is given, or an image, the item database or a label file cannot
/// be read or written.
pub fn run() -> anyhow::Result<()> {
    let mut write_labels = false;
    let mut paths = Vec::new();
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--write-labels" => write_labels = true,
            _ => paths.push(argument),
        }
    }
    if paths.is_empty() {
        eprintln!("Usage: snapit [--write-labels] <image>...");
        bail!("No images given");
    }

    let (prices_path, items_path) = ensure_database_files(&Config::default())?;
    let database = Database::load_from_file(&prices_path, &items_path)?;

    for path in paths {
        let path = Path::new(&path);
        let image = match image::open(path) {
            Ok(image) => image,
            Err(err) => {
                eprintln!("Skipping {}: {err}", path.display());
                continue;
            }
        };
        let result = snap(&image, &database)?;

        println!("{} ({} parts)", path.display(), result.items.len());
        for item in &result.items {
            println!(
                "  {:>3} x {:<40} {:>6.1}p {:>4}d",
                item.count, item.item_name, item.platinum, item.ducats
            );
        }

        if write_labels {
            let file_name = path
                .file_name()
                .context("Image path has no file name")?
                .to_string_lossy()
                .to_string();
            let labels_path = path.with_file_name(LABELS_FILE_NAME);
            update_labels(&labels_path, [(file_name, SnapLabel::from(&result))])?;
        }
    }
    Ok(())
}
