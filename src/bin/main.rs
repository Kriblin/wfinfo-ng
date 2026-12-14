use clap::Parser;
use wfinfo::{Args, Command, app};

fn main() -> anyhow::Result<()> {
    let mut args = Args::parse();
    match args.command.take() {
        None => app::wfinfo::run(&args),
        Some(Command::Settings) => app::settings::run(args.config_file.as_deref()),
        Some(Command::Relics { relic_type, count }) => app::relics::run(relic_type, count),
        Some(Command::AbilityTimer(arguments)) => app::ability_timer::run(arguments),
    }
}
