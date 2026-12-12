use std::{collections::HashMap, fs::read_to_string, path::Path};

use log::warn;
use serde_json::Value;

use crate::{
    error::{DatabaseError, Result},
    models::{
        item::{DucatItem, EquipmentItem, EquipmentType, FilteredItems, Relic},
        price::PriceItem,
    },
};

use super::{Database, Item, PrimeSet, SetPart};

impl Database {
    pub fn load_from_file(prices_path: &Path, filtered_items_path: &Path) -> Result<Database> {
        let price_table = Self::load_prices(prices_path)?;
        let filtered_items = Self::load_filtered_items(filtered_items_path)?;

        let (mut items, sets) = Self::process_items(
            filtered_items.eqmt,
            filtered_items.ignored_items,
            &price_table,
        );

        if let Some(item) = items.iter_mut().find(|item| item.name == "Forma Blueprint") {
            item.platinum = 35.0 / 3.0;
        };

        Ok(Database::new(items, sets, filtered_items.relics))
    }

    /// Loads the database from the snapshot in `test-data/`.
    #[cfg(test)]
    pub(crate) fn load_test_data() -> Result<Database> {
        Self::load_from_file(
            Path::new("test-data/prices.json"),
            Path::new("test-data/filtered_items.json"),
        )
    }

    fn load_prices(prices_path: &Path) -> Result<HashMap<String, f32>> {
        let text = read_to_string(prices_path).map_err(|e| {
            DatabaseError::FileNotFound(prices_path.to_path_buf(), Some(e.to_string()))
        })?;

        let price_list: Vec<PriceItem> = serde_json::from_str(&text).map_err(|e| {
            DatabaseError::InvalidFormat(format!("Failed to parse prices JSON: {}", e))
        })?;

        Ok(price_list
            .into_iter()
            .map(|item| (item.name, item.custom_avg))
            .collect())
    }

    fn load_filtered_items(filtered_items_path: &Path) -> Result<FilteredItems> {
        let text = read_to_string(filtered_items_path).map_err(|e| {
            DatabaseError::FileNotFound(filtered_items_path.to_path_buf(), Some(e.to_string()))
        })?;

        let mut json = serde_json::from_str(&text).map_err(|e| {
            DatabaseError::InvalidFormat(format!("Failed to parse filtered items JSON: {}", e))
        })?;

        remove_empty_relics_from_json(&mut json)?;

        serde_json::from_value(json).map_err(|e| {
            DatabaseError::InvalidFormat(format!("Failed to convert JSON to FilteredItems: {}", e))
                .into()
        })
    }

    fn process_items(
        eqmt: HashMap<String, EquipmentItem>,
        ignored_items: HashMap<String, DucatItem>,
        price_table: &HashMap<String, f32>,
    ) -> (Vec<Item>, Vec<PrimeSet>) {
        let mut items = Vec::new();
        let mut sets = Vec::new();

        for (equipment_name, equipment_item) in eqmt {
            let item_type = equipment_item.item_type;
            let set_name = format!("{} Set", equipment_name);
            let set_platinum = price_table.get(&set_name).copied();
            if set_platinum.is_none() {
                warn!("Failed to find price for item: {}", set_name);
            }

            let mut parts = Vec::new();
            for (name, ducat_item) in equipment_item.parts {
                let drop_name = drop_name_for(&name, item_type);
                let platinum = price_table
                    .get(&name)
                    .or_else(|| price_table.get(&format!("{} Blueprint", name)))
                    .copied();

                match platinum {
                    Some(platinum) => items.push(Item {
                        name: name.clone(),
                        drop_name: drop_name.clone(),
                        platinum,
                        ducats: ducat_item.ducats,
                    }),
                    None => warn!("Failed to find price for item: {}", name),
                }

                parts.push(SetPart {
                    name,
                    drop_name,
                    required: ducat_item.count.max(1),
                    platinum: platinum.unwrap_or(0.0),
                    ducats: ducat_item.ducats,
                    vaulted: ducat_item.vaulted,
                });
            }
            parts.sort_by(|a, b| a.name.cmp(&b.name));

            if let Some(platinum) = set_platinum {
                items.push(Item {
                    name: set_name.clone(),
                    drop_name: set_name.clone(),
                    platinum,
                    ducats: 0,
                });
            }

            sets.push(PrimeSet {
                name: set_name,
                item_type,
                vaulted: equipment_item.vaulted,
                platinum: set_platinum,
                parts,
            });
        }

        items.extend(ignored_items.into_keys().map(|name| Item {
            name: name.to_owned(),
            drop_name: name.to_owned(),
            platinum: 0.0,
            ducats: 0,
        }));
        sets.sort_by(|a, b| a.name.cmp(&b.name));

        (items, sets)
    }
}

/// Name of a part as it appears on the reward screen.
///
/// Warframe and Archwing components drop as blueprints, e.g. "Titania Prime Systems Blueprint".
fn drop_name_for(name: &str, item_type: EquipmentType) -> String {
    let item_is_part = name.ends_with("Systems")
        || name.ends_with("Neuroptics")
        || name.ends_with("Chassis")
        || name.ends_with("Harness")
        || name.ends_with("Wings");

    match item_type {
        EquipmentType::Warframes | EquipmentType::Archwing
            if item_is_part && !name.ends_with("Blueprint") =>
        {
            format!("{} Blueprint", name)
        }
        _ => name.to_owned(),
    }
}

fn remove_empty_relics_from_json(value: &mut Value) -> Result<()> {
    let relics = value
        .get_mut("relics")
        .and_then(|value| value.as_object_mut())
        .ok_or_else(|| DatabaseError::InvalidFormat("relics field is not an object".to_string()))?;

    for kind in relics.values_mut() {
        if let Some(kind) = kind.as_object_mut() {
            kind.retain(|_, relic| serde_json::from_value::<Relic>(relic.clone()).is_ok());
        }
    }
    Ok(())
}
