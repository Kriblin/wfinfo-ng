use image::DynamicImage;
use log::error;
use xcap::{Monitor, Window};

use crate::{config::CaptureMode, ui::state::WindowCaptureState};

pub fn find_window_by_title(title: &str, capture_state: &WindowCaptureState) -> Option<Window> {
    let title = title.to_string();
    match Window::all() {
        Ok(windows) => {
            let found = windows
                .into_iter()
                .find(|window| window.title().ok().as_ref() == Some(&title));

            if found.is_some() {
                capture_state.set_found(title);
            } else {
                capture_state.set_not_found(title);
            }
            found
        }
        Err(err) => {
            error!("Failed to get windows: {err}");
            capture_state.set_not_found(title);
            None
        }
    }
}

/// Where a capture is on the screen, used to place overlays over the game.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CaptureOrigin {
    /// Position of the captured window or monitor, in physical pixels.
    pub x: i32,
    pub y: i32,
    /// Scale factor of the monitor (physical pixels per logical point).
    pub scale: f32,
}

impl Default for CaptureOrigin {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            scale: 1.0,
        }
    }
}

pub fn capture_image(
    mode: &CaptureMode,
    window_title: &str,
    capture_state: &WindowCaptureState,
) -> Result<DynamicImage, String> {
    capture_image_with_origin(mode, window_title, capture_state).map(|(image, _)| image)
}

/// Captures the game and also returns where the capture is on the screen.
pub fn capture_image_with_origin(
    mode: &CaptureMode,
    window_title: &str,
    capture_state: &WindowCaptureState,
) -> Result<(DynamicImage, CaptureOrigin), String> {
    match mode {
        CaptureMode::Window => {
            let window = find_window_by_title(window_title, capture_state)
                .ok_or_else(|| "Warframe window not found during detection".to_string())?;
            let origin = CaptureOrigin {
                x: window.x().unwrap_or(0),
                y: window.y().unwrap_or(0),
                scale: window
                    .current_monitor()
                    .and_then(|monitor| monitor.scale_factor())
                    .unwrap_or(1.0),
            };
            window
                .capture_image()
                .map(|image| (DynamicImage::ImageRgba8(image), origin))
                .map_err(|err| format!("Failed to capture window: {err}"))
        }
        CaptureMode::Monitor => {
            let monitors =
                Monitor::all().map_err(|err| format!("Failed to get monitors: {err}"))?;
            let monitor = monitors
                .first()
                .ok_or_else(|| "No monitors found".to_string())?;
            capture_state.set_found("Primary Monitor".to_string());
            let origin = CaptureOrigin {
                x: monitor.x().unwrap_or(0),
                y: monitor.y().unwrap_or(0),
                scale: monitor.scale_factor().unwrap_or(1.0),
            };
            monitor
                .capture_image()
                .map(|image| (DynamicImage::ImageRgba8(image), origin))
                .map_err(|err| format!("Failed to capture monitor: {err}"))
        }
    }
}
