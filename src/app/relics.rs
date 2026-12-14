use std::collections::HashMap;

use anyhow::Context;

use crate::{
    config::Config,
    database::{Database, cache::ensure_database_files},
    models::item::{Refinement, Relic},
};

fn relic_values(database: &Database, relics: &HashMap<String, Relic>, relic_count: u32) {
    let mut sorted_relics: Vec<(String, Refinement, f32)> = relics
        .iter()
        .filter_map(|(name, item): (&String, &Relic)| {
            let refinements = [
                Refinement::Intact,
                Refinement::Exceptional,
                Refinement::Flawless,
                Refinement::Radiant,
            ];

            // Calculate values for each refinement
            let values: Vec<(Refinement, f32)> = refinements
                .into_iter()
                .map(|refinement| {
                    (
                        refinement,
                        database.shared_relic_value(item, refinement, relic_count),
                    )
                })
                .collect();

            // Find the refinement with the maximum value
            let max_value = values.iter().max_by(|a, b| a.1.total_cmp(&b.1));

            match max_value {
                Some((refinement, value)) => Some((name.to_owned(), *refinement, *value)),
                None => {
                    eprintln!(
                        "Warning: Could not determine best refinement for relic {}",
                        name
                    );
                    None
                }
            }
        })
        .collect();
    sorted_relics.sort_by(|a, b| b.2.total_cmp(&a.2));

    let list_length = 800;
    sorted_relics
        .iter()
        .take(list_length / 2)
        .for_each(|(name, refinement, value)| println!("{}:\t{:?}\t{}", name, refinement, value));
    if sorted_relics.len() > list_length / 2 {
        println!("...");
        sorted_relics
            .iter()
            .rev()
            .take((list_length / 2).min(sorted_relics.len() - (list_length / 2)))
            .rev()
            .for_each(|(name, refinement, value)| {
                println!("{}:\t{:?}\t{}", name, refinement, value)
            });
    }
}

fn best_trace_dump(database: &Database) {
    let mut relics = Vec::new();
    for (prefix, relic_group) in [
        ("Lith", &database.relics.lith),
        ("Meso", &database.relics.meso),
        ("Neo", &database.relics.neo),
        ("Axi", &database.relics.axi),
    ] {
        for (name, relic) in relic_group.iter() {
            let intact = database.shared_relic_value(relic, Refinement::Intact, 4);
            let radiant = database.shared_relic_value(relic, Refinement::Radiant, 4);
            relics.push((format!("{prefix} {name}"), radiant - intact));
        }
    }

    let mut sorted_relics = relics;
    sorted_relics.sort_by(|a, b| a.1.total_cmp(&b.1));

    println!("...");
    sorted_relics
        .iter()
        .for_each(|(name, value)| println!("{}:  \t{}", name, value));
}

/// Relic tier to show, or the best Void Trace use.
#[derive(Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum RelicType {
    Lith,
    Meso,
    Neo,
    Axi,
    /// Which relics give the most for the Void Traces spent on refining
    Tracedump,
}

/// Prints the value of the relics of one tier, refined with `relic_count` relics.
///
/// # Errors
///
/// Returns an error if the item database cannot be downloaded or loaded.
pub fn run(relic_type: RelicType, relic_count: u32) -> anyhow::Result<()> {
    let (prices_path, items_path) =
        ensure_database_files(&Config::default()).context("Error updating database files")?;

    // Load the database
    let database =
        Database::load_from_file(&prices_path, &items_path).context("Error loading database")?;

    let relics = match relic_type {
        RelicType::Lith => &database.relics.lith,
        RelicType::Meso => &database.relics.meso,
        RelicType::Neo => &database.relics.neo,
        RelicType::Axi => &database.relics.axi,
        RelicType::Tracedump => {
            best_trace_dump(&database);
            return Ok(());
        }
    };

    // Calculate and display relic values
    relic_values(&database, relics, relic_count);

    Ok(())
}
