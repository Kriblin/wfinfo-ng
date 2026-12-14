use log::warn;

use crate::{
    models::item::{Refinement, Relic},
    statistics::{self, Bucket},
};

use super::Database;

impl Database {
    /// The rewards of a relic as a value distribution. A reward without a price counts as worth
    /// nothing, so one missing price lowers the relic's value instead of zeroing all of it.
    fn relic_to_bucket(&self, relic: &Relic, refinement: Refinement) -> Bucket {
        let items = relic
            .rewards()
            .into_iter()
            .map(|(name, reward_type)| statistics::Item {
                value: self.reward_platinum(name),
                probability: refinement.chance(reward_type),
            })
            .collect();

        Bucket::new(items)
    }

    fn reward_platinum(&self, name: &str) -> f32 {
        match self.find_item_exact(name) {
            Ok(item) => item.platinum,
            Err(err) => {
                warn!("Failed to find item {name}: {err}");
                0.0
            }
        }
    }

    pub fn shared_relic_value(
        &self,
        relic: &Relic,
        refinement: Refinement,
        number_of_relics: u32,
    ) -> f32 {
        self.relic_to_bucket(relic, refinement)
            .expectation_of_best_of_n(number_of_relics)
    }

    /// Exact value of the best of four relics by enumerating every outcome; the reference
    /// `shared_relic_value` is tested against.
    #[cfg(test)]
    pub fn shared_relic_value_bruteforce(
        &self,
        relic: &Relic,
        refinement: Refinement,
        _number_of_relics: u32,
    ) -> f32 {
        let rewards: Vec<_> = relic
            .rewards()
            .into_iter()
            .map(|(name, reward_type)| (self.reward_platinum(name), refinement.chance(reward_type)))
            .collect();

        let mut value = 0.0;
        for r1 in &rewards {
            for r2 in &rewards {
                for r3 in &rewards {
                    for r4 in &rewards {
                        let max_value = [r1.0, r2.0, r3.0, r4.0]
                            .into_iter()
                            .max_by(|a, b| a.total_cmp(b))
                            .unwrap_or(0.0);

                        value += max_value * r1.1 * r2.1 * r3.1 * r4.1;
                    }
                }
            }
        }
        value
    }
}
