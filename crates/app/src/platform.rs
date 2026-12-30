//! The platform implementation the application talks to.
//!
//! Both crates expose the same module names (`app`, `ax`, `capture`, `keys`, `ocr`,
//! `pasteboard`, `permissions`, `share_card`, `window`), so the rest of the application
//! does not contain platform branches except where a coordinate system really differs.

#[cfg(target_os = "macos")]
pub use ribotran_macos::*;

#[cfg(target_os = "windows")]
pub use ribotran_windows::*;
