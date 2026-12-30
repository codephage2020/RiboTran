#![cfg(target_os = "windows")]

//! Windows platform integration for RiboTran: UI Automation selection, the clipboard
//! fallback, synthetic keys, screen capture with the system OCR engine, the floating panel
//! and the share card.
//!
//! The module layout mirrors `ribotran-macos`, so the application crate compiles against the
//! same names on both platforms.

pub mod app;
pub mod ax;
pub mod capture;
pub mod keys;
pub mod ocr;
pub mod pasteboard;
pub mod permissions;
pub mod share_card;
pub mod speech;
pub mod window;
