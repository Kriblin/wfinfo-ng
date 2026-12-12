use image::DynamicImage;
use log::{debug, info, warn};

use crate::{
    database::{Database, Item},
    error::Error,
    ocr::{normalize_string, reward_image_to_reward_names},
    theme::Theme,
    ui::overlay::Reward,
};

pub(super) fn run_detection(
    image: DynamicImage,
    database: &Database,
) -> Result<(Vec<Reward>, Theme, Vec<String>), Error> {
    let (text, theme) = reward_image_to_reward_names(image, None)?;
    let raw_text = text.clone();
    let text: Vec<String> = text.iter().map(|text| normalize_string(text)).collect();
    debug!("{:#?}", text);

    let items: Vec<Option<&Item>> = text
        .iter()
        .map(|text| database.find_item(text, None))
        .collect();

    let best = items
        .iter()
        .map(|item| {
            item.map(|item| {
                item.platinum
                    .max(item.ducats as f32 / 10.0 + item.platinum / 100.0)
            })
            .unwrap_or(0.0)
        })
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|best| best.0);

    let mut rewards = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(item) = item {
            let set_info = set_info(&item.name, database);
            info!(
                "{}\n\t{}\t{}\t{}\t{}",
                item.drop_name,
                item.platinum,
                item.ducats as f32 / 10.0,
                if Some(index) == best { "<----" } else { "" },
                set_info
            );
            rewards.push(Reward {
                name: item.drop_name.clone(),
                item_name: item.name.clone(),
                ownership: None,
                platinum: item.platinum,
                ducats: item.ducats,
                is_best: Some(index) == best,
                set_info,
            });
        } else {
            warn!("Unknown item\n\tUnknown");
        }
    }

    Ok((rewards, theme, raw_text))
}

/// Describes the set an item belongs to, e.g. "(Set:Titania Prime Set, Plat: 80)".
fn set_info(item_name: &str, database: &Database) -> String {
    match database.set_for_part(item_name) {
        Some((set, _)) => match set.platinum {
            Some(platinum) => format!("(Set:{}, Plat: {})", set.name, platinum),
            None => format!("(Set:{})", set.name),
        },
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_info_uses_exact_set_lookup() {
        let db = Database::load_test_data().expect("Failed to load database");
        assert!(set_info("Titania Prime Systems", &db).starts_with("(Set:Titania Prime Set"));
        assert!(set_info("Afuris Prime Barrel", &db).starts_with("(Set:Afuris Prime Set"));
        assert_eq!(set_info("Forma Blueprint", &db), "");
    }
}
