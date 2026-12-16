mod engine;
mod preprocessing;
mod text;

pub use crate::theme::detect_theme;
#[cfg(test)]
pub use engine::get_tessdata_path;
pub use engine::{
    Word, image_to_string, image_to_words, init_ocr, line_to_words, shutdown_ocr, with_ocr,
};
pub use preprocessing::{extract_parts, reward_card_anchors, reward_slot_at, reward_ui_scaling};
pub use text::{normalize_string, reward_image_to_reward_names};
