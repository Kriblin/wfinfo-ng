use std::{env, path::Path, sync::Mutex};

use image::DynamicImage;
use kreuzberg_tesseract::TesseractAPI as Tesseract;
use log::debug;

use crate::error::{OcrError, Result};

/// Shared Tesseract instance, created on first use.
///
/// Initialization errors (e.g. missing `eng.traineddata`) are returned to the caller instead of
/// panicking, and initialization is retried on the next call.
static OCR: Mutex<Option<Tesseract>> = Mutex::new(None);

fn create_tesseract() -> Result<Tesseract> {
    let ocr = Tesseract::new().map_err(|e| {
        OcrError::InitializationError(format!("Failed to create Tesseract instance: {e}"))
    })?;
    let datapath = get_tessdata_path();
    debug!("Initializing Tesseract with datapath: {}", datapath);
    ocr.init(&datapath, "eng").map_err(|e| {
        OcrError::InitializationError(format!(
            "Could not initialize Tesseract with datapath '{datapath}' (is eng.traineddata installed?): {e}"
        ))
    })?;
    Ok(ocr)
}

/// Runs `f` with the shared Tesseract instance, initializing it if necessary.
pub fn with_ocr<R>(f: impl FnOnce(&Tesseract) -> Result<R>) -> Result<R> {
    let mut guard = OCR
        .lock()
        .map_err(|e| OcrError::ProcessingError(format!("Failed to lock OCR mutex: {e}")))?;
    let ocr = match guard.take() {
        Some(ocr) => ocr,
        None => create_tesseract()?,
    };
    f(guard.insert(ocr))
}

/// Initializes the shared Tesseract instance up front so setup problems are reported early.
pub fn init_ocr() -> Result<()> {
    with_ocr(|_| Ok(()))
}

/// Releases the shared Tesseract instance before process exit.
pub fn shutdown_ocr() {
    if let Ok(mut guard) = OCR.lock() {
        guard.take();
    }
}

pub fn get_tessdata_path() -> String {
    if let Ok(prefix) = env::var("TESSDATA_PREFIX") {
        return prefix;
    }

    let local_path = Path::new("tessdata");
    if local_path.exists() && local_path.is_dir() && local_path.join("eng.traineddata").exists() {
        return local_path.to_string_lossy().to_string();
    }

    if let Ok(exe_path) = env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let exe_tessdata = exe_dir.join("tessdata");
        if exe_tessdata.exists()
            && exe_tessdata.is_dir()
            && exe_tessdata.join("eng.traineddata").exists()
        {
            return exe_tessdata.to_string_lossy().to_string();
        }
    }

    "/usr/share/tessdata".to_string()
}

pub fn image_to_string(ocr: &Tesseract, image: &DynamicImage) -> Result<String> {
    let buffer = image.as_flat_samples_u8().ok_or_else(|| {
        OcrError::ImageProcessingError("Failed to convert image to flat samples".to_string())
    })?;

    ocr.set_image(
        buffer.samples,
        image.width() as i32,
        image.height() as i32,
        3,
        3 * image.width() as i32,
    )
    .map_err(|e| OcrError::ProcessingError(format!("Failed to set image: {}", e)))?;

    ocr.get_utf8_text()
        .map_err(|e| OcrError::ProcessingError(format!("Failed to get text: {}", e)).into())
}

#[cfg(test)]
mod tests {
    use image::RgbImage;

    use super::*;

    #[test]
    fn ocr_initializes_and_processes_blank_image() {
        let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(64, 32, image::Rgb([255; 3])));
        let text = with_ocr(|ocr| image_to_string(ocr, &image)).expect("OCR should work");
        assert!(text.trim().is_empty(), "unexpected text: {text:?}");
    }
}
