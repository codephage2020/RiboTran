//! Region capture. RiboTran uses the system's region picker, which freezes the screen for
//! selection and requires the same Screen Recording permission, then runs Vision on the
//! chosen pixels.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("已取消")]
    Cancelled,
    #[error("截图失败：{0}")]
    Failed(String),
}

pub fn capture_interactively() -> Result<PathBuf, CaptureError> {
    let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "ribotran-capture-{}-{}-{seq}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_file(&path);
    // Let the window server remove the panel, menu, and translation overlay
    // before the interactive picker takes its frozen snapshot.
    std::thread::sleep(std::time::Duration::from_millis(120));
    let helper = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("RiboCapture")))
        .filter(|helper| helper.is_file());
    let mut picker = match helper {
        Some(helper) => std::process::Command::new(helper),
        None => {
            let mut picker = std::process::Command::new("/usr/sbin/screencapture");
            picker.args(["-i", "-x", "-t", "png"]);
            picker
        }
    };
    let status = match picker.arg(&path).status() {
        Ok(status) => status,
        Err(error) => {
            let _ = std::fs::remove_file(&path);
            return Err(CaptureError::Failed(error.to_string()));
        }
    };
    if !status.success() {
        let _ = std::fs::remove_file(&path);
        return Err(CaptureError::Cancelled);
    }
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.len() > 0 => Ok(path),
        _ => {
            let _ = std::fs::remove_file(&path);
            Err(CaptureError::Cancelled)
        }
    }
}
