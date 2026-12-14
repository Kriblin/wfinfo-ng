use std::{
    env,
    ffi::c_int,
    path::Path,
    sync::{Mutex, Once},
};

use image::{DynamicImage, GrayImage};
use log::debug;
use xberg_tesseract::{TessPageSegMode, TesseractAPI as Tesseract};

use crate::error::{OcrError, Result};

/// Shared Tesseract instance, created on first use.
///
/// Initialization errors (e.g. missing `eng.traineddata`) are returned to the caller instead of
/// panicking, and initialization is retried on the next call.
static OCR: Mutex<Option<Tesseract>> = Mutex::new(None);

/// Guards [`register_exit_hook`], so the hook is registered only once.
static REGISTER_EXIT_HOOK: Once = Once::new();

#[expect(unsafe_code, reason = "std has no binding for libc's atexit")]
unsafe extern "C" {
    /// libc's `atexit`: runs `callback` when the process exits.
    fn atexit(callback: extern "C" fn()) -> c_int;
}

/// Drops the shared instance before libtesseract's own exit-time cache check runs.
///
/// That check warns "WARNING! LEAK!" for every dictionary a live instance still holds. Statics
/// are never dropped, so tests and the dev tools, which never call [`shutdown_ocr`], hit it.
/// `try_lock` keeps exit from blocking on a thread that still holds the lock.
extern "C" fn release_ocr_at_exit() {
    if let Ok(mut guard) = OCR.try_lock() {
        guard.take();
    }
}

fn create_tesseract() -> Result<Tesseract> {
    let ocr = Tesseract::new().map_err(|e| {
        OcrError::Initialization(format!("Failed to create Tesseract instance: {e}"))
    })?;
    let datapath = get_tessdata_path();
    debug!("Initializing Tesseract with datapath: {datapath}");
    ocr.init(&datapath, "eng").map_err(|e| {
        OcrError::Initialization(format!(
            "Could not initialize Tesseract with datapath '{datapath}' (is eng.traineddata installed?): {e}"
        ))
    })?;
    register_exit_hook(&ocr);
    Ok(ocr)
}

/// Registers [`release_ocr_at_exit`] once, after libtesseract has set up its exit-time cleanup.
///
/// Exit handlers run in reverse order of registration. libtesseract creates its global
/// dictionary cache, and registers that cache's destructor, only when it first recognizes
/// something, not in `init`. One recognition of a blank image creates the cache first, so the hook
/// registered afterwards runs before the cache's leak check.
#[expect(unsafe_code, reason = "calls libc's atexit, see the SAFETY comment")]
fn register_exit_hook(ocr: &Tesseract) {
    REGISTER_EXIT_HOOK.call_once(|| {
        let blank =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 8, image::Rgb([255; 3])));
        if let Err(e) = image_to_string(ocr, &blank) {
            debug!("Tesseract warm-up failed: {e}");
        }
        // SAFETY: `atexit` only stores the pointer to a plain `extern "C" fn` without arguments,
        // which lives for the whole program.
        if unsafe { atexit(release_ocr_at_exit) } != 0 {
            debug!("Could not register the Tesseract exit hook");
        }
    });
}

/// Runs `f` with the shared Tesseract instance, initializing it if necessary.
pub fn with_ocr<R>(f: impl FnOnce(&Tesseract) -> Result<R>) -> Result<R> {
    let mut guard = OCR
        .lock()
        .map_err(|e| OcrError::Processing(format!("Failed to lock OCR mutex: {e}")))?;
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
        OcrError::ImageProcessing("Failed to convert image to flat samples".to_string())
    })?;

    ocr.set_image(
        buffer.samples,
        image.width() as i32,
        image.height() as i32,
        3,
        3 * image.width() as i32,
    )
    .map_err(|e| OcrError::Processing(format!("Failed to set image: {e}")))?;

    ocr.get_utf8_text()
        .map_err(|e| OcrError::Processing(format!("Failed to get text: {e}")).into())
}

/// Resolution reported to Tesseract for screenshots.
const SCREENSHOT_PPI: i32 = 300;

/// A word found by OCR, with its bounding box in image pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// Tesseract confidence, 0–100.
    pub confidence: f32,
}

impl Word {
    pub fn right(&self) -> i32 {
        self.left + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.top + self.height
    }
}

/// Recognizes scattered words in a grayscale image and returns them with their positions.
///
/// Uses sparse-text segmentation, which suits labels spread over a screen. The previous
/// segmentation mode is restored afterwards because the Tesseract instance is shared.
pub fn image_to_words(ocr: &Tesseract, image: &GrayImage) -> Result<Vec<Word>> {
    image_to_words_with_mode(ocr, image, TessPageSegMode::PSM_SPARSE_TEXT)
}

/// Recognizes one line of text, such as a number cut out of a screenshot.
pub fn line_to_words(ocr: &Tesseract, image: &GrayImage) -> Result<Vec<Word>> {
    image_to_words_with_mode(ocr, image, TessPageSegMode::PSM_SINGLE_LINE)
}

fn image_to_words_with_mode(
    ocr: &Tesseract,
    image: &GrayImage,
    mode: TessPageSegMode,
) -> Result<Vec<Word>> {
    let previous_mode = ocr
        .get_page_seg_mode()
        .map_err(|e| OcrError::Processing(format!("Failed to read segmentation mode: {e}")))?;
    ocr.set_page_seg_mode(mode)
        .map_err(|e| OcrError::Processing(format!("Failed to set segmentation mode: {e}")))?;

    let result = (|| {
        ocr.set_image(
            image.as_raw(),
            image.width() as i32,
            image.height() as i32,
            1,
            image.width() as i32,
        )
        .map_err(|e| OcrError::Processing(format!("Failed to set image: {e}")))?;
        // Screenshots carry no resolution; without one Tesseract guesses and logs a warning.
        // The value only applies to this image.
        ocr.set_source_resolution(SCREENSHOT_PPI)
            .map_err(|e| OcrError::Processing(format!("Failed to set resolution: {e}")))?;
        let tsv = ocr
            .get_tsv_text(0)
            .map_err(|e| OcrError::Processing(format!("Failed to get TSV text: {e}")))?;
        Ok(parse_tsv_words(&tsv))
    })();

    if let Err(e) = ocr.set_page_seg_mode(previous_mode) {
        debug!("Failed to restore segmentation mode: {e}");
    }
    result
}

/// Parses Tesseract TSV output and returns the word-level entries (level 5) that contain text.
///
/// Columns: level, page, block, paragraph, line, word, left, top, width, height, confidence, text.
pub fn parse_tsv_words(tsv: &str) -> Vec<Word> {
    tsv.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.splitn(12, '\t').collect();
            if fields.len() < 12 || fields[0] != "5" {
                return None;
            }
            let text = fields[11].trim();
            if text.is_empty() {
                return None;
            }
            Some(Word {
                text: text.to_string(),
                left: fields[6].parse().ok()?,
                top: fields[7].parse().ok()?,
                width: fields[8].parse().ok()?,
                height: fields[9].parse().ok()?,
                confidence: fields[10].parse().ok()?,
            })
        })
        .collect()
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

    #[test]
    fn parses_word_rows_from_tsv() {
        let tsv = "1\t1\t0\t0\t0\t0\t0\t0\t1920\t1080\t-1\t\n\
                   4\t1\t1\t1\t1\t0\t100\t360\t140\t24\t-1\t\n\
                   5\t1\t1\t1\t1\t1\t100\t360\t60\t24\t91.5\tBronco\n\
                   5\t1\t1\t1\t1\t2\t166\t360\t50\t24\t88\tPrime\n\
                   5\t1\t1\t1\t1\t3\t220\t360\t10\t24\t20\t \n";
        let words = parse_tsv_words(tsv);
        assert_eq!(
            words,
            [
                Word {
                    text: "Bronco".into(),
                    left: 100,
                    top: 360,
                    width: 60,
                    height: 24,
                    confidence: 91.5
                },
                Word {
                    text: "Prime".into(),
                    left: 166,
                    top: 360,
                    width: 50,
                    height: 24,
                    confidence: 88.0
                },
            ]
        );
        assert_eq!(words[0].right(), 160);
        assert_eq!(words[0].bottom(), 384);
    }

    #[test]
    fn image_to_words_restores_segmentation_mode() {
        let image = GrayImage::from_pixel(64, 32, image::Luma([255]));
        with_ocr(|ocr| {
            let before = ocr.get_page_seg_mode().unwrap();
            image_to_words(ocr, &image)?;
            assert_eq!(ocr.get_page_seg_mode().unwrap() as i32, before as i32);
            Ok(())
        })
        .expect("OCR should work");
    }
}
