//! Core, platform-independent parts of RiboTran: settings, prompts, the model client and
//! recovery from length rejections.

pub mod batch;
pub mod collection;
pub mod config;
pub mod document;
pub mod glossary;
pub mod history;
pub mod json;
pub mod keychain;
pub mod language;
pub mod local;
pub mod prompt;
pub mod provider;
pub mod rapid;
pub mod recognize;
pub mod review;
pub mod segment;
pub mod service;
pub mod store;
pub mod terminology;
pub mod translate;
pub mod tts;
pub mod update;

pub use config::{ModelRequestFormat, Settings, TextAction};
pub use prompt::ProcessingRequest;
pub use provider::{CheckReport, ModelError, check};
pub use service::{ServiceEntry, ServiceKind};
pub use store::Store;
