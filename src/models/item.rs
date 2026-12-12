use serde::Deserialize;
use std::collections::HashMap;

#[derive(Clone, Debug, Deserialize)]
pub struct DucatItem {
    #[serde(default)]
    pub ducats: usize,
    /// How many of this part one set needs.
    #[serde(default = "one")]
    pub count: u32,
    #[serde(default)]
    pub vaulted: bool,
}

fn one() -> u32 {
    1
}

#[derive(Copy, Clone, Debug, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EquipmentType {
    Warframes,
    Primary,
    Secondary,
    Melee,
    Sentinels,
    Archwing,
    #[serde(rename = "Arch-Gun")]
    ArchGun,
    Skins,
}

impl EquipmentType {
    pub const ALL: [EquipmentType; 8] = [
        EquipmentType::Warframes,
        EquipmentType::Primary,
        EquipmentType::Secondary,
        EquipmentType::Melee,
        EquipmentType::Sentinels,
        EquipmentType::Archwing,
        EquipmentType::ArchGun,
        EquipmentType::Skins,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            EquipmentType::Warframes => "Warframes",
            EquipmentType::Primary => "Primary",
            EquipmentType::Secondary => "Secondary",
            EquipmentType::Melee => "Melee",
            EquipmentType::Sentinels => "Sentinels",
            EquipmentType::Archwing => "Archwing",
            EquipmentType::ArchGun => "Arch-Gun",
            EquipmentType::Skins => "Skins",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct EquipmentItem {
    #[serde(rename = "type")]
    pub item_type: EquipmentType,
    pub vaulted: bool,
    pub parts: HashMap<String, DucatItem>,
}

#[derive(Copy, Clone, Debug)]
pub enum Refinement {
    Intact,
    Exceptional,
    Flawless,
    Radiant,
}

#[derive(Copy, Clone, Debug)]
pub enum RewardType {
    Common,
    Uncommon,
    Rare,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Relic {
    pub vaulted: bool,
    pub rare1: String,
    pub uncommon1: String,
    pub uncommon2: String,
    pub common1: String,
    pub common2: String,
    pub common3: String,
}

impl Relic {
    pub fn rewards(&self) -> [(&str, RewardType); 6] {
        [
            (&self.common1, RewardType::Common),
            (&self.common2, RewardType::Common),
            (&self.common3, RewardType::Common),
            (&self.uncommon1, RewardType::Uncommon),
            (&self.uncommon2, RewardType::Uncommon),
            (&self.rare1, RewardType::Rare),
        ]
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Relics {
    #[serde(rename = "Lith")]
    pub lith: HashMap<String, Relic>,
    #[serde(rename = "Neo")]
    pub neo: HashMap<String, Relic>,
    #[serde(rename = "Meso")]
    pub meso: HashMap<String, Relic>,
    #[serde(rename = "Axi")]
    pub axi: HashMap<String, Relic>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FilteredItems {
    pub errors: Vec<String>,
    pub relics: Relics,
    pub eqmt: HashMap<String, EquipmentItem>,
    pub ignored_items: HashMap<String, DucatItem>,
}

impl Refinement {
    pub fn chance(&self, reward_type: RewardType) -> f32 {
        match reward_type {
            RewardType::Common => self.common_chance(),
            RewardType::Uncommon => self.uncommon_chance(),
            RewardType::Rare => self.rare_chance(),
        }
    }

    pub fn common_chance(&self) -> f32 {
        match self {
            Refinement::Intact => 0.2533,
            Refinement::Exceptional => 0.2333,
            Refinement::Flawless => 0.2,
            Refinement::Radiant => 0.1667,
        }
    }

    pub fn uncommon_chance(&self) -> f32 {
        match self {
            Refinement::Intact => 0.11,
            Refinement::Exceptional => 0.13,
            Refinement::Flawless => 0.17,
            Refinement::Radiant => 0.20,
        }
    }

    pub fn rare_chance(&self) -> f32 {
        match self {
            Refinement::Intact => 0.02,
            Refinement::Exceptional => 0.04,
            Refinement::Flawless => 0.06,
            Refinement::Radiant => 0.1,
        }
    }
}
