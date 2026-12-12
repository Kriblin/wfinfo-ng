use image::DynamicImage;
use log::debug;

use crate::{error::Result, theme::Theme};

use super::{detect_theme, extract_parts, image_to_string, with_ocr};

pub fn normalize_string(string: &str) -> String {
    string.replace(|c: char| !c.is_ascii_alphabetic(), "")
}

pub fn reward_image_to_reward_names(
    image: DynamicImage,
    theme: Option<Theme>,
) -> Result<(Vec<String>, Theme)> {
    let theme = match theme {
        Some(theme) => theme,
        None => detect_theme(&image)?,
    };

    let parts = extract_parts(&image, theme.clone());
    debug!("Extracted {} part images", parts.len());

    let results = with_ocr(|ocr| {
        parts
            .iter()
            .map(|part_image| image_to_string(ocr, part_image))
            .collect::<Result<Vec<_>>>()
    })?;

    Ok((results, theme))
}
