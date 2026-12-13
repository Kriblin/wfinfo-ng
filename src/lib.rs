// Linking Tesseract both statically and from the system makes no sense; fail early with a hint.
#[cfg(all(feature = "static-tesseract", feature = "system-tesseract"))]
compile_error!(
    "The features `static-tesseract` and `system-tesseract` exclude each other: build with \
     `--no-default-features --features system-tesseract` to link the system Tesseract."
);

pub mod app;
mod capture;
mod config;
mod database;
mod error;
mod inventory;
mod market;
mod models;
mod ocr;
mod snapit;
mod statistics;
mod theme;
mod ui;

pub use config::{Args, Command};
