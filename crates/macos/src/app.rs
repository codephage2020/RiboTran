//! Application-level macOS state: the accessory activation policy and the frontmost app.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWorkspace};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontmostApplication {
    pub pid: i32,
    pub bundle_id: Option<String>,
    pub name: Option<String>,
}

impl FrontmostApplication {
    pub fn is_self(&self) -> bool {
        self.pid == std::process::id() as i32
    }
}

pub fn frontmost_application() -> Option<FrontmostApplication> {
    let workspace = NSWorkspace::sharedWorkspace();
    let application = workspace.frontmostApplication()?;
    Some(FrontmostApplication {
        pid: application.processIdentifier(),
        bundle_id: application
            .bundleIdentifier()
            .map(|value| value.to_string()),
        name: application.localizedName().map(|value| value.to_string()),
    })
}

/// The frontmost pid alone, for callers that poll it often and need no application details.
pub fn frontmost_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|application| application.processIdentifier())
}

/// Whether this process is the frontmost application. Settings polls system permissions
/// only then, so the grants panel does not wake up in the background.
pub fn is_frontmost() -> bool {
    frontmost_pid() == Some(self_pid())
}

/// macOS has no shell window separate from its application: the desktop belongs to Finder,
/// an ordinary app, and a Finder target with nothing focused simply finds no text.
pub fn foreground_is_shell() -> bool {
    false
}

/// A menu bar app has no Dock icon and never becomes the active application when its panel
/// is shown. Call this once on the main thread after the platform initializes NSApplication.
pub fn set_accessory_activation_policy() {
    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    let application = NSApplication::sharedApplication(marker);
    application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}

pub fn self_pid() -> i32 {
    std::process::id() as i32
}

/// Bring the application forward for a standard window such as Settings. The panel itself
/// never calls this: it must appear without taking the user out of their application.
pub fn activate_application() {
    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(marker).activate();
}

/// `CFBundleShortVersionString` from the running bundle, when the binary is inside one.
pub fn bundle_short_version() -> Option<String> {
    use objc2_foundation::{NSBundle, NSString};

    let bundle = NSBundle::mainBundle();
    let info = bundle.infoDictionary()?;
    let key = NSString::from_str("CFBundleShortVersionString");
    let value = info.objectForKey(&key)?;
    let text = value.downcast_ref::<NSString>()?.to_string();
    if text.is_empty() { None } else { Some(text) }
}
