use clap::Parser;
use wfinfo::{
    app,
    config::{Args, Command},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = Args::parse();
    match args.command.take() {
        None => app::wfinfo::run(args),
        Some(Command::Settings) => app::settings::run(),
        Some(Command::Relics { relic_type, count }) => app::relics::run(relic_type, count),
        Some(Command::AbilityTimer(arguments)) => Ok(app::ability_timer::run(arguments)?),
    }
}
