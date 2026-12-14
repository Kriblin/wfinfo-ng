use std::{error::Error, path::PathBuf};

use crate::{config::Config, ui::settings::SettingsApp};

/// Opens the settings window for the config file passed with `--config-file`, or the default one.
pub fn run(config_file: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    let config_path = Config::resolve_file_path(config_file.as_deref())?;
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "WFinfo-rs Settings",
        options,
        Box::new(|cc| {
            crate::ui::theme::install(&cc.egui_ctx);
            Ok(Box::new(SettingsApp::new(config_path)))
        }),
    )
    .map_err(|e| Box::new(e) as Box<dyn Error>)
}
