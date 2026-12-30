//! Menu bar item, global shortcuts and configuration watching.

use std::cell::RefCell;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender, unbounded};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui::{App, AsyncApp, Entity, Timer, WeakEntity};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use notify::Watcher;
use ribotran_core::config::{Shortcut, ShortcutAction};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::platform::window::PrimaryButton;
use crate::state::{AppState, PanelMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    ShowPanel,
    TogglePanel,
    OpenSettings,
    OpenService,
    CopyForAgent,
    Quit,
    ReloadConfig,
    ImproveSelection,
    TranslateSelection,
    CaptureText,
    LayerParagraph,
    LayerWindow,
    /// The document window: read a file and translate it whole.
    TranslateFile,
    /// The tray menu's 原处翻译: the pointer is on the menu, so the window itself is the
    /// target rather than the paragraph under the pointer.
    LayerPreviousWindow,
}

thread_local! {
    static SETTINGS_ITEM: RefCell<Option<MenuItem>> = const { RefCell::new(None) };
    static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
    static HOTKEY_MANAGER: RefCell<Option<GlobalHotKeyManager>> = const { RefCell::new(None) };
    static WATCHER: RefCell<Option<notify::RecommendedWatcher>> = const { RefCell::new(None) };
    static HOTKEY_SENDER: RefCell<Option<Sender<Command>>> = const { RefCell::new(None) };
    static HOTKEY_ISSUES: RefCell<HashMap<&'static str, &'static str>> = RefCell::new(HashMap::new());
    static REGISTERED_HOTKEYS: RefCell<Vec<HotKey>> = const { RefCell::new(Vec::new()) };
    /// The two menu entries whose labels carry a shortcut.
    static TRAY_ACTIONS: RefCell<Option<(MenuItem, MenuItem)>> = const { RefCell::new(None) };
}

static HOTKEY_COMMANDS: OnceLock<Mutex<HashMap<u32, Command>>> = OnceLock::new();
static HOTKEY_HANDLER_INSTALLED: OnceLock<()> = OnceLock::new();
/// The application that was frontmost before RiboTran's own menu took over; 0 when unknown.
static PREVIOUS_APPLICATION: AtomicI32 = AtomicI32::new(0);

/// Keep the menu's 划词翻译 and 原处翻译 pointed at the window the user was working in.
/// Clicking the menu puts this process's own tray window in front, so that case, the shell
/// and the panel are all skipped.
fn remember_previous_application() {
    let Some(application) = crate::platform::app::frontmost_application() else {
        return;
    };
    if !application.is_self() && !crate::platform::app::foreground_is_shell() {
        PREVIOUS_APPLICATION.store(application.pid, Ordering::Relaxed);
    }
}

pub(crate) fn previous_application() -> Option<i32> {
    match PREVIOUS_APPLICATION.load(Ordering::Relaxed) {
        0 => None,
        pid => Some(pid),
    }
}

pub fn install(cx: &mut App, state: Entity<AppState>) {
    let (sender, receiver) = unbounded::<Command>();
    install_tray(sender.clone(), &state.read(cx).settings);
    let mut recognition = state.read(cx).settings.recognize_service.clone();
    let mut local_only = state.read(cx).settings.local_only;
    cx.observe(&state, move |state, cx| {
        let settings = &state.read(cx).settings;
        if settings.recognize_service != recognition || settings.local_only != local_only {
            recognition.clone_from(&settings.recognize_service);
            local_only = settings.local_only;
            update_tray_labels(settings);
        }
    })
    .detach();
    install_hotkeys(sender.clone(), &state.read(cx).settings);
    install_watcher(sender.clone(), state.read(cx).store.path());
    spawn_command_loop(cx, state.downgrade(), receiver);
    install_local_interface(cx, state.downgrade());
    // Bind only after the panel and its receiver are ready. A request sent as
    // soon as the port opens must not fall back to a headless translation.
    state.update(cx, |state, cx| state.reconcile_server(cx));
    spawn_clipboard_loop(cx, state.downgrade());
    spawn_selection_loop(cx, state.downgrade());
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        loop {
            if state
                .update(cx, |state, cx| {
                    if state.settings.check_updates {
                        state.check_updates(cx);
                    }
                })
                .is_err()
            {
                break;
            }
            Timer::after(Duration::from_secs(24 * 3600)).await;
        }
    })
    .detach();
}

/// Requests from the local HTTP interface that need the running app, such as opening the
/// panel with a caller's text.
fn install_local_interface(cx: &mut App, state: WeakEntity<AppState>) {
    let (sender, receiver) = unbounded::<crate::server::UiRequest>();
    crate::server::set_ui_sender(sender);
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(request) = receiver.recv().await {
            match request {
                crate::server::UiRequest::Translate(input) => {
                    input.dispatch(|text| {
                        state
                            .update(cx, |state, cx| state.translate_in_panel(text, cx))
                            .unwrap_or(false)
                    });
                }
                #[cfg(target_os = "macos")]
                crate::server::UiRequest::Card { args, reply } => {
                    let _ = reply.try_send(crate::api::Tool::Card.http(args));
                }
            }
        }
    })
    .detach();
}

/// The clipboard watcher. It polls rather than subscribing, because both platforms expose
/// a clipboard sequence number and neither has a cheap event for text changes.
fn spawn_clipboard_loop(cx: &mut App, state: WeakEntity<AppState>) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            Timer::after(Duration::from_millis(700)).await;
            remember_previous_application();
            let alive = state.update(cx, |state, cx| state.poll_tick(cx)).is_ok();
            if !alive {
                return;
            }
        }
    })
    .detach();
}

/// Only one enabled instance should respond to a drag on this desktop.
/// The lock follows the process and is released on exit, including crashes.
fn claim_bar(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.try_lock()?;
    Ok(file)
}

/// An instance without permission must also release a lock acquired before revocation.
fn can_monitor_selection(
    owner: &mut Option<std::fs::File>,
    enabled: bool,
    trusted: impl FnOnce() -> bool,
) -> bool {
    if enabled && trusted() {
        return true;
    }
    *owner = None;
    false
}

/// The press and release edges since the previous poll. A tap can begin and end between
/// two polls; the platform reports it as one event, and it owns both edges so a quick
/// selection is not lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ButtonEdges {
    pressed: bool,
    released: bool,
}

fn button_edges(button: PrimaryButton, was_down: bool) -> ButtonEdges {
    let down = button == PrimaryButton::Down;
    let tapped = button == PrimaryButton::Tapped;
    ButtonEdges {
        pressed: (down && !was_down) || tapped,
        released: (was_down && !down) || tapped,
    }
}

/// A press belongs to the window it started on, even if releasing it closes that
/// window and returns focus to a document with text still selected.
#[derive(Default)]
struct SelectionGesture {
    was_down: bool,
    started_on_panel: bool,
    panel_was_visible: bool,
}

impl SelectionGesture {
    fn sample(
        &mut self,
        button: PrimaryButton,
        panel: PanelMode,
        over_panel: impl FnOnce() -> bool,
    ) -> ButtonEdges {
        let mut edges = button_edges(button, self.was_down);
        let visible = panel != PanelMode::Hidden;
        if edges.pressed {
            // A short click can dismiss the bar or the full panel between samples.
            self.started_on_panel = (visible && over_panel())
                || (button == PrimaryButton::Tapped && self.panel_was_visible && !visible);
        }
        if edges.released && std::mem::take(&mut self.started_on_panel) {
            edges.released = false;
        }
        self.was_down = button == PrimaryButton::Down;
        // An outside release retires the previous bar immediately. The next tap
        // belongs to the document even if AX is still reading that release.
        self.panel_was_visible = visible && !(panel == PanelMode::Bar && edges.released);
        edges
    }
}

// On Windows another process can consume GetAsyncKeyState's recent-press bit.
// Sample the actual down state several times during a 50 ms drag. macOS has a
// cumulative press counter and can keep its slower cadence.
const BUTTON_POLL: Duration =
    Duration::from_millis(if cfg!(target_os = "windows") { 15 } else { 120 });
const BAR_CHECK: Duration = Duration::from_millis(360);
const SELECTION_RETRY: Duration = Duration::from_millis(200);

fn spawn_selection_loop(cx: &mut App, state: WeakEntity<AppState>) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let _ = crate::platform::window::primary_button();
        let mut gesture = SelectionGesture::default();
        #[cfg(target_os = "macos")]
        let mut monitor = None;
        #[cfg(target_os = "macos")]
        let mut warm_pid: Option<i32> = None;
        let mut poll = BUTTON_POLL;
        let mut next_check = Instant::now() + BAR_CHECK;
        let mut retry = None;
        let mut owner = None;
        let lock_path = std::env::temp_dir().join("com.ribotran.selection.lock");
        loop {
            Timer::after(poll).await;
            let button = crate::platform::window::primary_button();
            let now = Instant::now();
            let Ok(()) = state.update(cx, |state, cx| {
                if !can_monitor_selection(
                    &mut owner,
                    state.settings.selection_bar,
                    crate::platform::permissions::accessibility_trusted,
                ) {
                    poll = BAR_CHECK;
                    #[cfg(target_os = "macos")]
                    {
                        monitor = None;
                        warm_pid = None;
                    }
                    retry = None;
                    gesture = SelectionGesture::default();
                    state.cancel_selection_reads();
                    state.dismiss_action_bar(cx);
                    return;
                }
                // Chromium only exposes its web accessibility tree after
                // AXEnhancedUserInterface is set, and takes about two seconds to build
                // it. Ask as soon as an application comes forward so the first
                // selection is answered at once instead of waiting out that gap.
                #[cfg(target_os = "macos")]
                {
                    let frontmost = crate::platform::app::frontmost_pid().filter(|pid| {
                        *pid != crate::platform::app::self_pid()
                            && !crate::platform::app::foreground_is_shell()
                    });
                    if frontmost != warm_pid {
                        state.cancel_selection_reads();
                        retry = None;
                        warm_pid = frontmost;
                        if let Some(pid) = frontmost {
                            std::thread::spawn(move || {
                                crate::platform::ax::prepare_accessibility(pid);
                            });
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                let tracker =
                    monitor.get_or_insert_with(crate::platform::window::DragMonitor::install);
                poll = BUTTON_POLL;
                let edges = gesture.sample(button, state.panel_mode, || state.pointer_over_panel());
                // Keep sampling while a double-click settles. A new press supersedes
                // any pending read, including a click on the panel's close button.
                if edges.pressed {
                    retry = None;
                    state.cancel_selection_reads();
                }
                if edges.released {
                    if owner.is_none() {
                        match claim_bar(&lock_path) {
                            Ok(lock) => owner = Some(lock),
                            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return,
                            Err(err) => eprintln!("划词动作条无法获取锁：{err}"),
                        }
                    }
                    #[cfg(target_os = "macos")]
                    let drag = tracker.take_bounds();
                    #[cfg(target_os = "windows")]
                    let drag = None;
                    retry = state
                        .selection_released(drag, cx)
                        .map(|request| (now + SELECTION_RETRY, request));
                }
                if let Some((due, request)) = retry
                    && now >= due
                {
                    retry = None;
                    state.selection_retry(request, cx);
                }
                if now >= next_check {
                    next_check = now + BAR_CHECK;
                    if !gesture.was_down && !edges.released {
                        state.selection_check(cx);
                    }
                }
            }) else {
                return;
            };
        }
    })
    .detach();
}

fn spawn_command_loop(cx: &mut App, state: WeakEntity<AppState>, receiver: Receiver<Command>) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(command) = receiver.recv().await {
            // Capture and in-place edits refer to a particular external window.
            // Don't replay them after a delayed or denied authorization.
            if matches!(
                command,
                Command::TranslateFile
                    | Command::CaptureText
                    | Command::ImproveSelection
                    | Command::LayerParagraph
                    | Command::LayerWindow
                    | Command::LayerPreviousWindow
            ) && state
                .read_with(cx, |state, _| {
                    state.credentials == crate::state::CredentialAccess::Pending
                })
                .unwrap_or(false)
            {
                let _ = state.update(cx, |state, cx| state.show_panel(false, cx));
                continue;
            }
            match command {
                Command::Quit => {
                    let _ = state.update(cx, |state, _| {
                        state.restore_pasteboard();
                        state.server = None;
                    });
                    let _ = cx.update(|app| app.quit());
                    return;
                }
                Command::OpenSettings => {
                    let _ = cx.update(crate::app::open_settings);
                }
                Command::CopyForAgent => {
                    let _ = state.update(cx, |state, cx| match state.copy_agent_handoff(cx) {
                        Ok(()) => state.set_toast("已复制，请粘贴给本机 Agent".into(), cx),
                        Err(error) => {
                            state.set_toast(error, cx);
                            state.show_panel(false, cx);
                        }
                    });
                }
                Command::OpenService => {
                    let _ = cx.update(|cx| {
                        crate::settings::request_tab("open");
                        crate::app::open_settings(cx);
                    });
                }
                Command::TranslateFile => {
                    let _ = cx.update(crate::app::translate_file);
                }
                Command::ShowPanel => {
                    let _ = state.update(cx, |state, cx| state.show_panel_from_menu(cx));
                }
                Command::TogglePanel => {
                    let _ = state.update(cx, |state, cx| state.toggle_panel(cx));
                }
                Command::ReloadConfig => {
                    let _ = state.update(cx, |state, cx| state.reload_config(cx));
                }
                Command::ImproveSelection => {
                    let _ = state.update(cx, |state, cx| state.improve_selection(cx));
                }
                Command::TranslateSelection => {
                    let _ = state.update(cx, |state, cx| state.translate_selection(cx));
                }
                Command::CaptureText => {
                    let _ = state.update(cx, |state, cx| state.capture_text(cx));
                }
                Command::LayerParagraph => {
                    let _ = state.update(cx, |state, cx| state.layer_translate(false, cx));
                }
                Command::LayerWindow => {
                    let _ = state.update(cx, |state, cx| state.layer_translate(true, cx));
                }
                Command::LayerPreviousWindow => {
                    let application = previous_application();
                    let _ = state.update(cx, |state, cx| {
                        state.layer_translate_for(true, application, cx);
                    });
                }
            }
        }
    })
    .detach();
}

/// The menu entry for an action, with the key that performs it.
///
/// Win32 menus right-align whatever follows a tab; a macOS menu has no such column, so
/// the chord follows the title with a gap instead.
fn menu_label(
    title: &str,
    settings: &ribotran_core::config::Settings,
    action: ShortcutAction,
) -> String {
    match settings.shortcut_for(action) {
        #[cfg(target_os = "windows")]
        Some(shortcut) => format!("{title}\t{}", crate::panel::shortcut_glyphs(shortcut)),
        #[cfg(not(target_os = "windows"))]
        Some(shortcut) => format!("{title}  {}", crate::panel::shortcut_glyphs(shortcut)),
        None => title.to_string(),
    }
}

pub fn update_version_label(status: &ribotran_core::update::Status) {
    SETTINGS_ITEM.with(|item| {
        if let Some(item) = item.borrow().as_ref() {
            match status {
                ribotran_core::update::Status::Available(tag) => {
                    item.set_text(format!("设置…  可在「关于」下载 {tag}"))
                }
                _ => item.set_text("设置…"),
            }
        }
    });
}

fn capture_menu_label(settings: &ribotran_core::config::Settings) -> String {
    let destination = crate::state::privacy::capture_destination(settings);
    menu_label(
        &format!("截图翻译 · {destination}"),
        settings,
        ShortcutAction::CaptureText,
    )
}

fn install_tray(sender: Sender<Command>, settings: &ribotran_core::config::Settings) {
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let command = match event.id().0.as_str() {
            "show" => Command::ShowPanel,
            "selection" => Command::TranslateSelection,
            "capture" => Command::CaptureText,
            "layer" => Command::LayerPreviousWindow,
            "file" => Command::TranslateFile,
            "copy-for-agent" => Command::CopyForAgent,
            "open-service" => Command::OpenService,
            "settings" => Command::OpenSettings,
            "quit" => Command::Quit,
            _ => return,
        };
        let _ = sender.send_blocking(command);
    }));

    let menu = Menu::new();
    let show = MenuItem::with_id("show", "显示 RiboTran", true, None);
    let selection = MenuItem::with_id("selection", "划词翻译", true, None);
    let capture = MenuItem::with_id("capture", capture_menu_label(settings), true, None);
    let layer = MenuItem::with_id(
        "layer",
        menu_label("原处翻译", settings, ShortcutAction::TranslationLayer),
        true,
        None,
    );
    let file = MenuItem::with_id("file", "翻译文件…", true, None);
    let copy_agent = MenuItem::with_id("copy-for-agent", "复制给 Agent", true, None);
    let open_service = MenuItem::with_id("open-service", "开放服务…", true, None);
    let settings_item = MenuItem::with_id("settings", "设置…", true, None);
    SETTINGS_ITEM.with(|item| *item.borrow_mut() = Some(settings_item.clone()));
    let separator_one = PredefinedMenuItem::separator();
    let separator_two = PredefinedMenuItem::separator();
    let quit = MenuItem::with_id("quit", "退出 RiboTran", true, None);
    {
        let items: [&dyn muda::IsMenuItem; 11] = [
            &show,
            &selection,
            &capture,
            &layer,
            &file,
            &separator_one,
            &copy_agent,
            &open_service,
            &settings_item,
            &separator_two,
            &quit,
        ];
        let _ = menu.append_items(&items);
    }
    TRAY_ACTIONS.with(|slot| *slot.borrow_mut() = Some((capture, layer)));

    // A menu-bar template needs a transparent silhouette at Retina resolution.
    // The Windows tray displays the full-colour app artwork.
    #[cfg(target_os = "macos")]
    let resource = include_bytes!("../../../packaging/icons/Tray.png");
    #[cfg(target_os = "windows")]
    let resource = include_bytes!("../../../packaging/browser-extension/icon-32.png");
    let icon = image::load_from_memory(resource).ok().and_then(|image| {
        let pixels = image.to_rgba8();
        let (width, height) = pixels.dimensions();
        Icon::from_rgba(pixels.into_raw(), width, height).ok()
    });
    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("RiboTran");
    if let Some(icon) = icon {
        #[cfg(target_os = "macos")]
        {
            builder = builder.with_icon_templated(icon);
        }
        #[cfg(target_os = "windows")]
        {
            builder = builder.with_icon(icon);
        }
    }
    match builder.build() {
        Ok(tray) => {
            TRAY.with(|slot| *slot.borrow_mut() = Some(tray));
        }
        // CreateWindowExW can fail without setting a last error. Code 0 formats as success.
        #[cfg(target_os = "windows")]
        Err(tray_icon::Error::OsError(error)) if error.raw_os_error() == Some(0) => {
            eprintln!("无法创建菜单栏图标：Windows 未提供错误原因");
        }
        Err(error) => eprintln!("无法创建菜单栏图标：{error}"),
    }
}

fn install_hotkeys(sender: Sender<Command>, settings: &ribotran_core::config::Settings) {
    let Ok(manager) = GlobalHotKeyManager::new() else {
        eprintln!("无法初始化全局快捷键");
        return;
    };
    HOTKEY_SENDER.with(|slot| *slot.borrow_mut() = Some(sender.clone()));
    HOTKEY_MANAGER.with(|slot| *slot.borrow_mut() = Some(manager));
    HOTKEY_COMMANDS.get_or_init(|| Mutex::new(HashMap::new()));

    if HOTKEY_HANDLER_INSTALLED.set(()).is_ok() {
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state != HotKeyState::Pressed {
                return;
            }
            let command = HOTKEY_COMMANDS
                .get()
                .and_then(|commands| commands.lock().ok())
                .and_then(|commands| commands.get(&event.id).copied());
            if let Some(command) = command
                && let Some(sender) = HOTKEY_SENDER.with(|slot| slot.borrow().clone())
            {
                let _ = sender.send_blocking(command);
            }
        }));
    }
    register_hotkeys(settings);
}

pub fn reregister_hotkeys(settings: &ribotran_core::config::Settings) {
    update_tray_labels(settings);
    unregister_all();
    register_hotkeys(settings);
}

/// Keep the tray labels in step with the shortcuts the user configured.
fn update_tray_labels(settings: &ribotran_core::config::Settings) {
    TRAY_ACTIONS.with(|slot| {
        let borrowed = slot.borrow();
        let Some((capture, layer)) = borrowed.as_ref() else {
            return;
        };
        capture.set_text(capture_menu_label(settings));
        layer.set_text(menu_label(
            "原处翻译",
            settings,
            ShortcutAction::TranslationLayer,
        ));
    });
}

/// Stop every global shortcut, so a recorded combination reaches the recorder instead of
/// firing the action it is already bound to.
pub fn suspend_hotkeys() {
    unregister_all();
}

fn unregister_all() {
    HOTKEY_MANAGER.with(|slot| {
        let manager = slot.borrow();
        let Some(manager) = manager.as_ref() else {
            return;
        };
        REGISTERED_HOTKEYS.with(|registered| {
            for hotkey in registered.borrow().iter() {
                let _ = manager.unregister(*hotkey);
            }
            registered.borrow_mut().clear();
        });
    });
    if let Some(store) = HOTKEY_COMMANDS.get()
        && let Ok(mut store) = store.lock()
    {
        store.clear();
    }
}

pub(crate) fn shortcut_issue(action: ShortcutAction) -> Option<&'static str> {
    if HOTKEY_MANAGER.with(|slot| slot.borrow().is_none()) {
        return Some("全局快捷键不可用，请从菜单操作");
    }
    HOTKEY_ISSUES.with(|issues| issues.borrow().get(action.key()).copied())
}

fn shortcut_issue_for(action: ShortcutAction, reason: &'static str) {
    HOTKEY_ISSUES.with(|issues| {
        issues.borrow_mut().entry(action.key()).or_insert(reason);
    });
}

fn register_hotkeys(settings: &ribotran_core::config::Settings) {
    let entries = [
        (ShortcutAction::ShowPanel, Command::TogglePanel),
        (ShortcutAction::CaptureText, Command::CaptureText),
        (ShortcutAction::TranslationLayer, Command::LayerParagraph),
        (ShortcutAction::ImproveSelection, Command::ImproveSelection),
    ];
    let mut commands = HashMap::new();
    HOTKEY_ISSUES.with(|issues| issues.borrow_mut().clear());
    HOTKEY_MANAGER.with(|slot| {
        let manager = slot.borrow();
        let Some(manager) = manager.as_ref() else {
            return;
        };
        let mut registered = Vec::new();
        for (action, command) in entries {
            let Some(shortcut) = settings.shortcut_for(action) else {
                continue;
            };
            let Some(hotkey) = hotkey_for(shortcut) else {
                shortcut_issue_for(action, "系统无法识别，请换一个组合");
                eprintln!("无法识别快捷键：{}", shortcut.configuration_text());
                continue;
            };
            let id = hotkey.id();
            if let Err(error) = manager.register(hotkey) {
                shortcut_issue_for(action, "注册失败，可能已被其他应用占用");
                eprintln!("无法注册快捷键 {}：{error}", shortcut.configuration_text());
                continue;
            }
            commands.insert(id, command);
            registered.push(hotkey);
        }
        if let Some(layer) = settings.shortcut_for(ShortcutAction::TranslationLayer) {
            let whole_window = layer.with_shift();
            if let Some(hotkey) = hotkey_for(&whole_window) {
                let id = hotkey.id();
                if manager.register(hotkey).is_ok() {
                    commands.insert(id, Command::LayerWindow);
                    registered.push(hotkey);
                } else {
                    shortcut_issue_for(
                        ShortcutAction::TranslationLayer,
                        "整窗快捷键注册失败，请换一个组合",
                    );
                }
            }
        }
        REGISTERED_HOTKEYS.with(|stored| *stored.borrow_mut() = registered);
    });
    if let Some(store) = HOTKEY_COMMANDS.get()
        && let Ok(mut store) = store.lock()
    {
        *store = commands;
    }
}

/// An editor value must survive a settings reload and the system hotkey parser.
pub(crate) fn supports_shortcut(shortcut: &Shortcut) -> bool {
    shortcut
        .configuration_text()
        .parse::<Shortcut>()
        .as_ref()
        .ok()
        == Some(shortcut)
        && hotkey_for(shortcut).is_some()
}

fn hotkey_for(shortcut: &Shortcut) -> Option<HotKey> {
    let mut parts = Vec::new();
    if shortcut.modifiers.control {
        parts.push("Control");
    }
    if shortcut.modifiers.option {
        parts.push("Alt");
    }
    if shortcut.modifiers.shift {
        parts.push("Shift");
    }
    if shortcut.modifiers.command {
        parts.push("Meta");
    }
    let key = hotkey_key(&shortcut.key);
    parts.push(&key);
    HotKey::from_str(&parts.join("+")).ok()
}

fn hotkey_key(key: &str) -> String {
    match key {
        "return" => "Enter".to_string(),
        "escape" => "Escape".to_string(),
        "space" => "Space".to_string(),
        "tab" => "Tab".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "up" => "Up".to_string(),
        "down" => "Down".to_string(),
        "left" => "Left".to_string(),
        "right" => "Right".to_string(),
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        "comma" => "Comma".to_string(),
        "period" => "Period".to_string(),
        "slash" => "Slash".to_string(),
        "backslash" => "Backslash".to_string(),
        "semicolon" => "Semicolon".to_string(),
        "quote" => "Quote".to_string(),
        "minus" => "Minus".to_string(),
        "equal" => "Equal".to_string(),
        "backquote" => "Backquote".to_string(),
        "bracketleft" => "BracketLeft".to_string(),
        "bracketright" => "BracketRight".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

fn install_watcher(sender: Sender<Command>, path: &std::path::Path) {
    let directory = match path.parent() {
        Some(directory) => directory.to_path_buf(),
        None => return,
    };
    if let Err(error) = std::fs::create_dir_all(&directory) {
        eprintln!("无法监视配置文件：{error}");
        return;
    }
    let filename = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    let watcher =
        notify::recommended_watcher(move |event: Result<notify::Event, notify::Error>| {
            let Ok(event) = event else {
                return;
            };
            // The store writes a temporary file and renames it over the real one, so the
            // event usually names `config.json.tmp`; accept either.
            let relevant = event.paths.iter().any(|candidate| {
                let name = candidate.file_name();
                name == Some(filename.as_os_str())
                    || name.is_some_and(|name| name == "config.json.tmp")
                    || name.is_some_and(|name| name == "check.json")
            });
            if relevant {
                let _ = sender.send_blocking(Command::ReloadConfig);
            }
        });
    match watcher {
        Ok(mut watcher) => {
            if let Err(error) = watcher.watch(&directory, notify::RecursiveMode::NonRecursive) {
                eprintln!("无法监视配置文件：{error}");
                return;
            }
            WATCHER.with(|slot| *slot.borrow_mut() = Some(watcher));
        }
        Err(error) => eprintln!("无法初始化配置监视：{error}"),
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;
    #[test]
    fn only_persist_shortcuts_that_can_be_reloaded_and_registered() {
        for combo in ["option+a", "control+return", "command+comma", "option+f12"] {
            assert!(supports_shortcut(&combo.parse().unwrap()), "{combo}");
        }
        let mut unsupported: Shortcut = "option+a".parse().unwrap();
        for key in ["unknown", "§", "+"] {
            unsupported.key = key.to_owned();
            assert!(!supports_shortcut(&unsupported));
        }
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn closing_a_panel_owns_the_release_and_allows_the_next_drag() {
        use PrimaryButton::{Down, Tapped, Up};
        for panel in [PanelMode::Full, PanelMode::Bar] {
            for click in [vec![Down, Down, Up], vec![Tapped]] {
                let mut gesture = SelectionGesture::default();
                gesture.sample(Up, panel, || false);
                for button in click {
                    let mode = if button == Down {
                        panel
                    } else {
                        PanelMode::Hidden
                    };
                    let edges = gesture.sample(button, mode, || true);
                    assert!(!edges.released);
                }
                gesture.sample(Down, PanelMode::Hidden, || false);
                assert!(gesture.sample(Up, PanelMode::Hidden, || false).released);
            }
        }
    }

    #[test]
    fn replacing_a_bar_keeps_the_next_quick_selection() {
        let mut gesture = SelectionGesture::default();
        for panel in [PanelMode::Bar, PanelMode::Hidden] {
            assert!(
                gesture
                    .sample(PrimaryButton::Tapped, panel, || false)
                    .released
            );
        }
    }

    #[test]
    fn a_drag_started_outside_the_panel_survives_focus_loss() {
        let mut gesture = SelectionGesture::default();
        gesture.sample(PrimaryButton::Down, PanelMode::Full, || false);
        assert!(
            gesture
                .sample(PrimaryButton::Up, PanelMode::Hidden, || false)
                .released
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn short_drags_work_without_the_recent_press_bit() {
        let poll = BUTTON_POLL.as_millis();
        for start in 1..=poll {
            let mut gesture = SelectionGesture::default();
            let mut releases = 0;
            for t in (0..=100).step_by(poll as usize) {
                let button = if (start..start + 50).contains(&t) {
                    PrimaryButton::Down
                } else {
                    PrimaryButton::Up
                };
                if gesture.sample(button, PanelMode::Hidden, || false).released {
                    releases += 1;
                }
            }
            assert_eq!(releases, 1, "drag started at {start} ms");
        }
    }

    #[test]
    fn untrusted_instances_skip_monitoring_and_release_the_bar_lock() {
        let path = std::env::temp_dir().join(format!("ribotran-bar-access-{}", std::process::id()));
        let mut owner = None;
        assert!(!can_monitor_selection(&mut owner, true, || false));
        assert!(can_monitor_selection(&mut owner, true, || true));
        owner = Some(claim_bar(&path).unwrap());
        assert!(can_monitor_selection(&mut owner, true, || true));
        assert!(owner.is_some());
        assert!(!can_monitor_selection(&mut owner, true, || false));
        assert!(owner.is_none());
        owner = Some(claim_bar(&path).unwrap());
        assert!(!can_monitor_selection(&mut owner, false, || panic!(
            "disabled"
        )));
        assert!(owner.is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn action_bar_has_one_owner_and_recovers_on_exit() {
        let path = std::env::temp_dir().join(format!("ribotran-bar-test-{}", std::process::id()));
        let first = claim_bar(&path).unwrap();
        assert_eq!(
            claim_bar(&path).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(first);
        drop(claim_bar(&path).unwrap());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_tap_between_polls_still_releases_a_selection() {
        assert_eq!(
            button_edges(PrimaryButton::Tapped, false),
            ButtonEdges {
                pressed: true,
                released: true,
            }
        );
    }

    #[test]
    fn a_held_press_emits_one_edge_on_each_side() {
        assert_eq!(
            button_edges(PrimaryButton::Down, false),
            ButtonEdges {
                pressed: true,
                released: false,
            }
        );
        assert_eq!(
            button_edges(PrimaryButton::Down, true),
            ButtonEdges {
                pressed: false,
                released: false,
            }
        );
        assert_eq!(
            button_edges(PrimaryButton::Up, true),
            ButtonEdges {
                pressed: false,
                released: true,
            }
        );
        assert_eq!(
            button_edges(PrimaryButton::Up, false),
            ButtonEdges {
                pressed: false,
                released: false,
            }
        );
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use global_hotkey::hotkey::Modifiers;

    #[test]
    fn windows_global_shortcuts_use_meta_for_command_and_control_for_ctrl() {
        let command: Shortcut = "command+shift+c".parse().expect("a parseable shortcut");
        let hotkey = hotkey_for(&command).expect("a command shortcut");
        assert!(hotkey.mods.contains(Modifiers::META));
        assert!(!hotkey.mods.contains(Modifiers::CONTROL));

        let control: Shortcut = "control+alt+a".parse().expect("a parseable shortcut");
        let hotkey = hotkey_for(&control).expect("a control shortcut");
        assert!(hotkey.mods.contains(Modifiers::CONTROL));
        assert!(!hotkey.mods.contains(Modifiers::META));
    }
}

#[cfg(test)]
mod tray_tests {
    use super::*;

    #[test]
    fn a_tray_label_carries_the_configured_shortcut() {
        let mut settings = ribotran_core::config::Settings::default();
        let shortcut: Shortcut = "option+s".parse().expect("a parseable shortcut");
        settings.set_shortcut(ShortcutAction::CaptureText, Some(shortcut.clone()));
        let label = menu_label("截图翻译", &settings, ShortcutAction::CaptureText);
        let separator = if cfg!(target_os = "windows") {
            "\t"
        } else {
            "  "
        };
        assert_eq!(
            label,
            format!(
                "截图翻译{separator}{}",
                crate::panel::shortcut_glyphs(&shortcut)
            )
        );
    }

    #[test]
    fn an_unbound_tray_action_shows_only_its_title() {
        let mut settings = ribotran_core::config::Settings::default();
        settings.set_shortcut(ShortcutAction::TranslationLayer, None);
        assert_eq!(
            menu_label("原处翻译", &settings, ShortcutAction::TranslationLayer),
            "原处翻译"
        );
    }
}
