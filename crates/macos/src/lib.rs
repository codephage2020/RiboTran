#![cfg(target_os = "macos")]

//! macOS platform integration for RiboTran: Accessibility selection, the clipboard
//! fallback, global shortcuts' synthetic keys, permissions and the non-activating panel.

pub mod accessibility;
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
