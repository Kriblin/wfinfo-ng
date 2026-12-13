// Linking Tesseract both statically and from the system makes no sense; fail early with a hint.
#[cfg(all(feature = "static-tesseract", feature = "system-tesseract"))]
compile_error!(
    "The features `static-tesseract` and `system-tesseract` exclude each other: build with \
     `--no-default-features --features system-tesseract` to link the system Tesseract."
);

pub mod app;
pub mod capture;
pub mod config;
pub mod database;
pub mod error;
pub mod inventory;
pub mod market;
pub mod models;
pub mod ocr;
pub mod snapit;
pub mod statistics;
pub mod theme;
pub mod ui;
