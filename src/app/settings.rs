use std::path::PathBuf;

use crate::{config::Config, ui::settings::SettingsApp};

/// Opens the settings window for the config file passed with `--config-file`, or the default one.
///
/// # Errors
///
/// Returns an error if the config file path cannot be resolved or the window cannot be created.
pub fn run(config_file: Option<PathBuf>) -> anyhow::Result<()> {
    let config_path = Config::resolve_file_path(config_file.as_deref())?;
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "WFinfo-rs Settings",
        options,
        Box::new(|cc| {
            crate::ui::theme::install(&cc.egui_ctx);
            Ok(Box::new(SettingsApp::new(config_path)))
        }),
    )?;
    Ok(())
}
