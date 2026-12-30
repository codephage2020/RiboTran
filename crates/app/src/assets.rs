//! Kubai Line icons from kubai-icons-static 0.36.0. GPUI uses the SVG alpha
//! mask with the control's foreground. See NOTICE for the bundled licenses.
use gpui::{AssetSource, Result, SharedString};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal => $file:literal),+ $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("icons/", $name, ".svg"),
               include_bytes!(concat!("../../../packaging/icons/kubai/", $file, ".svg")))),+
        ];
    };
}

icons! {
    "translate" => "languages",
    "pen" => "pencil-line",
    "voice" => "audio-lines",
    "keyboard" => "keyboard",
    "info" => "info",
    "more" => "more-horizontal",
    "plus" => "plus",
    "check" => "check",
    "close" => "x",
    "delete" => "trash",
    "arrow-up" => "arrow-up",
    "arrow-down" => "arrow-down",
    "arrow-right" => "arrow-right",
    "swap" => "arrow-left-right",
    "chevron-down" => "chevron-down",
    "chevron-up" => "chevron-up",
    "previous" => "chevron-left",
    "next" => "chevron-right",
    "play" => "play",
    "stop" => "stop",
    "search" => "search",
    "external" => "external-link",
    "listen" => "volume-2",
    "settings" => "settings",
    "copy" => "copy",
    "bookmark" => "bookmark",
    "picture" => "image",
    "retry" => "rotate-ccw",
    "reader" => "file-text",
    "bilingual" => "rows",
    "columns" => "columns-2",
    "save" => "download",
    "scan" => "scan",
    "bolt" => "zap",
    "qr" => "qr-code",
    "book" => "book-open-text",
    "model" => "sparkles",
    "brief" => "list",
    "formal" => "mail",
    "reply" => "reply",
    "globe" => "globe",
    "pointer" => "cursor-arrow",
    "panel" => "app-window",
}

pub const BRAND: &str = "icons/ribotran.png";
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == BRAND {
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../../../packaging/browser-extension/icon-128.png"
            ))));
        }
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .map(|(name, _)| *name)
            .chain([BRAND])
            .filter(|name| name.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}
