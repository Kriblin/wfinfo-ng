use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::app::{ability_timer, relics::RelicType};

/// Command-line arguments for WFinfo-rs
///
/// Without a subcommand, the main app starts.
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
pub struct Args {
    /// Tool to run instead of the main app
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Path to the `EE.log` file located in the game installation directory
    ///
    /// Most likely located at `~/.local/share/Steam/steamapps/compatdata/230410/pfx/drive_c/users/steamuser/AppData/Local/Warframe/EE.log`
    #[arg(short, long)]
    pub game_log_file_path: Option<PathBuf>,

    /// Warframe Window Name
    ///
    /// Some systems may require the window name to be specified (e.g. when using gamescope)
    #[arg(short, long)]
    pub window_name: Option<String>,

    /// Hotkey for manual detection
    #[arg(long)]
    pub hotkey: Option<String>,

    /// Hotkey for Snap-it on the inventory screen
    #[arg(long)]
    pub snapit_hotkey: Option<String>,

    /// Delay in milliseconds after detection before capturing the screen
    #[arg(long)]
    pub capture_delay_ms: Option<u64>,

    /// Log level (error, warn, info, debug, trace, off)
    #[arg(long)]
    pub log_level: Option<String>,

    /// Whether to show log timestamps
    #[arg(short, long)]
    pub log_timestamps: Option<bool>,

    /// Path to the config file
    #[arg(short, long)]
    pub config_file: Option<PathBuf>,
}

/// Tools that share the `wfinfo-rs` binary with the main app.
#[derive(Subcommand, Debug, Clone, PartialEq)]
pub enum Command {
    /// Open the settings window on its own
    Settings,
    /// Show the platinum value of relics
    ///
    /// Example: `wfinfo-rs relics neo 2` for Neo relics refined with 2 relics.
    Relics {
        /// Relic tier, or `tracedump` for the best use of Void Traces
        #[arg(value_enum)]
        relic_type: RelicType,
        /// Number of relics in the refinement, from 1 (solo) to 4 (full squad)
        #[arg(default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=4))]
        count: u32,
    },
    /// Keep track of ESO ability timeouts
    ///
    /// When one ability is used too often within a short time, Cephalon Simaris disables it.
    /// This tool lets you know when you can safely use it again.
    ///
    /// Example for Saryn's 4th: `wfinfo-rs ability-timer 4 10`
    AbilityTimer(ability_timer::Arguments),
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn parse(arguments: &[&str]) -> Result<Args, clap::Error> {
        Args::try_parse_from(std::iter::once("wfinfo-rs").chain(arguments.iter().copied()))
    }

    #[test]
    fn command_definition_is_valid() {
        Args::command().debug_assert();
    }

    #[test]
    fn no_subcommand_starts_the_main_app() {
        let args = parse(&["--hotkey", "F11", "-w", "Warframe"]).unwrap();
        assert_eq!(args.command, None);
        assert_eq!(args.hotkey.as_deref(), Some("F11"));
        assert_eq!(args.window_name.as_deref(), Some("Warframe"));
    }

    #[test]
    fn parses_relics() {
        assert_eq!(
            parse(&["relics", "neo", "2"]).unwrap().command,
            Some(Command::Relics {
                relic_type: RelicType::Neo,
                count: 2
            })
        );
        assert_eq!(
            parse(&["relics", "axi"]).unwrap().command,
            Some(Command::Relics {
                relic_type: RelicType::Axi,
                count: 4
            })
        );
        assert!(parse(&["relics", "requiem"]).is_err());
        assert!(parse(&["relics"]).is_err());
        assert!(parse(&["relics", "neo", "0"]).is_err());
        assert!(parse(&["relics", "neo", "5"]).is_err());
    }

    #[test]
    fn ability_timer_rejects_keys_outside_1_to_4() {
        assert!(parse(&["ability-timer", "0", "10"]).is_err());
        assert!(parse(&["ability-timer", "5", "10"]).is_err());
    }

    #[test]
    fn parses_ability_timer_and_settings() {
        assert_eq!(
            parse(&["ability-timer", "4", "10"]).unwrap().command,
            Some(Command::AbilityTimer(ability_timer::Arguments {
                ability_key: ability_timer::AbilityKey::Four,
                timeout: 10.0
            }))
        );
        assert_eq!(
            parse(&["settings"]).unwrap().command,
            Some(Command::Settings)
        );
    }
}
