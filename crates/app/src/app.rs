//! GPUI application entry and window setup.

use std::path::PathBuf;

use gpui::{
    App, Bounds, Focusable, Global, KeyBinding, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, point, prelude::*, px, size,
};

use ribotran_core::{Settings, Store};

use crate::document_view::DocumentView;
use crate::layer::LayerView;
use crate::panel::{self, PanelView};
use crate::services;
use crate::settings::SettingsView;
use crate::state::AppState;
use crate::text_area;
use crate::theme::{BAR_HEIGHT, BAR_MIN_WIDTH, PANEL_WIDTH};

pub struct Services {
    pub state: gpui::Entity<AppState>,
}

impl Global for Services {}

pub fn init(store: Store, settings: Settings, cx: &mut App) {
    crate::platform::app::set_accessory_activation_policy();
    bind_keys(cx);

    let state = cx.new(|cx| AppState::load(store, settings, cx));
    // A profile without secrets starts synchronously. Defer its launch
    // actions only after the global state, windows and UI receiver exist.
    let ready_at_start = state.read(cx).credentials == crate::state::CredentialAccess::Ready;
    cx.set_global(Services {
        state: state.clone(),
    });

    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(PANEL_WIDTH), px(560.)));
    let panel = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: None,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some("com.ribotran.RiboTran".to_string()),
                // The window also renders the action bar, which is one row high and as wide
                // as its controls; a panel-sized minimum would refuse to shrink it.
                window_min_size: Some(size(px(BAR_MIN_WIDTH), px(BAR_HEIGHT))),
                window_decorations: None,
                tabbing_identifier: None,
            },
            |window, cx| {
                let view = cx.new(|cx| PanelView::new(state.clone(), cx));
                #[cfg(target_os = "macos")]
                view.update(cx, |_, cx| {
                    cx.observe_window_activation(window, |_, _, cx| cx.notify())
                        .detach();
                });
                // The theme is chosen at render time, so a system appearance change only needs
                // a repaint, not new state.
                let subscription = window.observe_window_appearance({
                    let view = view.downgrade();
                    move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }
                });
                view.update(cx, |view, _| view.watch_appearance(subscription));
                state.update(cx, |state, _| {
                    state.panel = Some(view.downgrade());
                });
                view
            },
        )
        .expect("open panel window");

    let (ns_view, panel_handle) = panel
        .update(cx, |_, window, _| {
            (
                crate::native_window::native_view(window),
                window.window_handle(),
            )
        })
        .ok()
        .map(|(view, handle)| (view, Some(handle)))
        .unwrap_or((None, None));
    if let Some(ns_view) = ns_view {
        crate::platform::window::configure_panel(ns_view);
        #[cfg(target_os = "macos")]
        crate::native_window::install_glass(ns_view, crate::theme::PANEL_RADIUS.into());
    }
    state.update(cx, |state, _| {
        state.panel_ns_view = ns_view;
        state.panel_handle = panel_handle;
    });

    let layer_bounds = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
    let layer = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(layer_bounds)),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                display_id: None,
                window_background: WindowBackgroundAppearance::Transparent,
                app_id: Some("com.ribotran.RiboTran".to_string()),
                window_min_size: None,
                window_decorations: None,
                tabbing_identifier: None,
            },
            |window, cx| {
                let view = cx.new(LayerView::new);
                // The overlay is reused for every translation, so the observer lives as long
                // as the view does.
                let subscription = window.observe_window_appearance({
                    let view = view.downgrade();
                    move |_, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    }
                });
                view.update(cx, |view, _| view.watch_appearance(subscription));
                view
            },
        )
        .expect("open translation layer window");
    let (layer_ns_view, layer_handle, layer_view) = layer
        .update(cx, |_, window, cx| {
            (
                crate::native_window::native_view(window),
                window.window_handle(),
                cx.entity(),
            )
        })
        .map(|(ns_view, handle, view)| (ns_view, Some(handle), Some(view)))
        .unwrap_or((None, None, None));
    if let Some(ns_view) = layer_ns_view {
        crate::platform::window::configure_overlay(ns_view);
    }
    state.update(cx, |state, _| {
        state.layer_ns_view = layer_ns_view;
        state.layer_handle = layer_handle;
        state.layer_view = layer_view;
    });

    services::install(cx, state);
    if ready_at_start {
        cx.defer(after_credentials);
    }
    if std::env::var_os("RIBOTRAN_OPEN_SETTINGS").is_some() {
        cx.defer(open_settings);
    }
}

/// Document, capture and submit-on-launch requests need the selected service's credentials.
pub(crate) fn after_credentials(cx: &mut App) {
    let state = cx.global::<Services>().state.clone();
    if std::env::var_os("RIBOTRAN_SHOW_PANEL").is_some() {
        let state = state.clone();
        cx.defer(move |cx| {
            state.update(cx, |state, cx| state.show_panel(false, cx));
        });
    }
    if let Ok(source) = std::env::var("RIBOTRAN_SUBMIT") {
        let state = state.clone();
        cx.defer(move |cx| {
            let panel = state.read(cx).panel.clone();
            let Some(panel) = panel else {
                return;
            };
            let _ = panel.update(cx, |panel, cx| panel.set_source(source.clone(), cx));
            state.update(cx, |state, cx| state.show_panel(false, cx));
            cx.defer(move |cx| {
                let _ = panel.update(cx, |panel, cx| panel.submit_now(cx));
            });
        });
    }
    if std::env::var_os("RIBOTRAN_LAYER_TEST").is_some() {
        let state = state.clone();
        cx.defer(move |cx| {
            state.update(cx, |state, cx| state.layer_preview(cx));
        });
    }
    if std::env::var_os("RIBOTRAN_CAPTURE_TEST").is_some() {
        let state = state.clone();
        cx.defer(move |cx| {
            state.update(cx, |state, cx| state.capture_text(cx));
        });
    }
    if std::env::var_os("RIBOTRAN_OPEN_SETTINGS").is_none()
        && !state.read(cx).store.exists()
        && !state.read(cx).is_configured()
        && std::env::var_os("RIBOTRAN_SUBMIT").is_none()
        && std::env::var_os("RIBOTRAN_SHOW_PANEL").is_none()
    {
        // A new profile can try the bundled dictionary on either platform,
        // including machines without a system model or any network access.
        cx.defer(move |cx| state.update(cx, |state, cx| state.show_panel(false, cx)));
    }
    if let Ok(path) = std::env::var("RIBOTRAN_OPEN_DOCUMENT") {
        cx.defer(move |cx| open_document_window(cx, PathBuf::from(path)));
    }
}

pub fn open_settings(cx: &mut App) {
    let state = cx.global::<Services>().state.clone();
    // The panel is a nonactivating panel, so it is the key window while the application is
    // not the active one. Keying another window then sends AppKit's spurious
    // `windowDidBecomeKey` to the panel, and GPUI answers that event by resigning the key
    // window while still holding the window lock — which deadlocks the main thread. Taking
    // the panel down first leaves no other key window to notify.
    state.update(cx, |state, cx| state.hide_panel(cx));
    // An open window is reused, but a tab the panel asked for still has to be honoured.
    if let Some(handle) = state.read(cx).settings_handle
        && let Some(window_handle) = handle.downcast::<SettingsView>()
        && window_handle
            .update(cx, |view, window, cx| {
                view.apply_requested_tab(cx);
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }

    cx.activate(true);
    const WIDTH: f32 = 720.;
    const HEIGHT: f32 = 496.;
    const MIN_WIDTH: f32 = 640.;
    const MIN_HEIGHT: f32 = 420.;
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    #[cfg(target_os = "macos")]
    let bounds =
        if let Some((top, height)) = crate::native_window::settings_frame(HEIGHT, MIN_HEIGHT) {
            Bounds::new(
                point(bounds.origin.x, px(top)),
                size(bounds.size.width, px(height)),
            )
        } else {
            bounds
        };
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("设置".into()),
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(16.), px(21.))),
            }),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: true,
            is_minimizable: false,
            display_id: None,
            window_background: if cfg!(target_os = "macos") {
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Opaque
            },
            app_id: Some("com.ribotran.RiboTran".to_string()),
            window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
            window_decorations: None,
            tabbing_identifier: None,
        },
        |window, cx| {
            #[cfg(target_os = "macos")]
            if let Some(ns_view) = crate::native_window::native_view(window) {
                crate::native_window::install_glass(ns_view, 0.);
            }
            let view = cx.new(|cx| SettingsView::new(state.clone(), cx));
            #[cfg(target_os = "macos")]
            view.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, _, cx| cx.notify())
                    .detach();
            });
            // The root handles the tab and action chords. Without focus the window sits in
            // front but ignores them until something inside is clicked.
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus);
            #[cfg(target_os = "macos")]
            window.on_next_frame(move |window, _| {
                if let Some(view) = crate::native_window::native_view(window) {
                    crate::native_window::focus_window(view);
                }
            });
            // The theme is chosen at render time, so a system appearance change only needs
            // a repaint, not new state.
            let subscription = window.observe_window_appearance({
                let view = view.downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                }
            });
            view.update(cx, |view, _| view.watch_appearance(subscription));
            view
        },
    );
    match opened {
        Ok(handle) => {
            let any_handle = handle
                .update(cx, |_, window, _| window.window_handle())
                .ok();
            state.update(cx, |state, _| {
                state.settings_handle = any_handle;
            });
            crate::platform::app::activate_application();
            let _ = handle.update(cx, |view, window, cx| {
                window.activate_window();
                if let Some(ns_view) = crate::native_window::native_view(window) {
                    crate::platform::window::focus_window(ns_view);
                    window.focus(&view.focus_handle(cx));
                }
            });
        }
        Err(error) => eprintln!("could not open settings: {error}"),
    }
}

/// Ask for a file, then translate it in the document window.
pub fn translate_file(cx: &mut App) {
    let state = cx.global::<Services>().state.clone();
    state.update(cx, |state, cx| state.hide_panel(cx));
    cx.spawn(async move |cx| {
        if let Some(file) = rfd::AsyncFileDialog::new()
            .set_title("翻译文件")
            .add_filter("文档", ribotran_core::document::EXTENSIONS)
            .pick_file()
            .await
        {
            let _ = cx.update(|cx| open_document_window(cx, file.path().to_path_buf()));
        }
    })
    .detach();
}

/// Show the document window, or reuse it for another file. The job starts before the
/// window is built, so a large file is already being unpacked while the first frame draws.
pub fn open_document_window(cx: &mut App, path: PathBuf) {
    let state = cx.global::<Services>().state.clone();
    state.update(cx, |state, cx| state.hide_panel(cx));

    if let Some(handle) = state.read(cx).document_handle
        && let Some(handle) = handle.downcast::<DocumentView>()
    {
        let reuse_path = path.clone();
        let reused = handle
            .update(cx, |_, window, cx| {
                state.update(cx, |state, cx| state.open_document(reuse_path, cx));
                window.activate_window();
                if let Some(ns_view) = crate::native_window::native_view(window) {
                    crate::platform::window::focus_window(ns_view);
                }
            })
            .is_ok();
        if reused {
            crate::platform::app::activate_application();
            return;
        }
    }

    cx.activate(true);
    let bounds = Bounds::centered(None, size(px(980.), px(760.)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("翻译文件".into()),
                appears_transparent: cfg!(target_os = "macos"),
                traffic_light_position: Some(point(px(18.), px(25.))),
            }),
            focus: true,
            show: true,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: true,
            is_minimizable: false,
            display_id: None,
            window_background: if cfg!(target_os = "macos") {
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Opaque
            },
            app_id: Some("com.ribotran.RiboTran".to_string()),
            window_min_size: Some(size(px(560.), px(420.))),
            window_decorations: None,
            tabbing_identifier: None,
        },
        |window, cx| {
            #[cfg(target_os = "macos")]
            if let Some(ns_view) = crate::native_window::native_view(window) {
                crate::native_window::install_glass(ns_view, 0.);
            }
            let view_state = state.clone();
            view_state.update(cx, |state, cx| state.open_document(path, cx));
            let view = cx.new(|cx| DocumentView::new(view_state, cx));
            #[cfg(target_os = "macos")]
            view.update(cx, |_, cx| {
                cx.observe_window_activation(window, |_, _, cx| cx.notify())
                    .detach();
            });
            // The root handles the reading chords, so it needs the keyboard from the start.
            let focus = view.read(cx).focus_handle(cx);
            window.focus(&focus);
            let subscription = window.observe_window_appearance({
                let view = view.downgrade();
                move |_, cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                }
            });
            view.update(cx, |view, _| view.watch_appearance(subscription));
            view
        },
    );
    match opened {
        Ok(handle) => {
            let any_handle = handle
                .update(cx, |_, window, _| window.window_handle())
                .ok();
            state.update(cx, |state, _| {
                state.document_handle = any_handle;
            });
            crate::platform::app::activate_application();
            let _ = handle.update(cx, |_, window, _| {
                window.activate_window();
                if let Some(ns_view) = crate::native_window::native_view(window) {
                    crate::platform::window::focus_window(ns_view);
                }
            });
        }
        Err(error) => eprintln!("could not open document window: {error}"),
    }
}

fn primary(suffix: &str) -> String {
    #[cfg(target_os = "macos")]
    let modifier = "cmd";
    #[cfg(target_os = "windows")]
    let modifier = "ctrl";
    format!("{modifier}-{suffix}")
}

fn bind_keys(cx: &mut App) {
    let mut bindings = Vec::new();
    for context in ["Panel", "TextInput"] {
        bindings.extend([
            KeyBinding::new("escape", panel::HidePanel, Some(context)),
            KeyBinding::new("enter", panel::Submit, Some(context)),
            KeyBinding::new(&primary("enter"), panel::ConfirmImprovement, Some(context)),
            KeyBinding::new(&primary("r"), panel::Reply, Some(context)),
            KeyBinding::new("tab", panel::NextAction, Some(context)),
            KeyBinding::new("shift-tab", panel::PreviousAction, Some(context)),
            KeyBinding::new(&primary("c"), panel::CopyResult, Some(context)),
            KeyBinding::new(
                &format!("shift-{}", primary("c")),
                panel::CopyImage,
                Some(context),
            ),
            KeyBinding::new(&primary("."), panel::StopRequest, Some(context)),
            KeyBinding::new(&primary(","), panel::OpenSettings, Some(context)),
            KeyBinding::new(&primary("l"), panel::EditForeignLanguage, Some(context)),
            KeyBinding::new(&primary("k"), panel::AskEditor, Some(context)),
            KeyBinding::new(&primary("e"), panel::Explain, Some(context)),
            KeyBinding::new(&primary("["), panel::PreviousDraft, Some(context)),
            KeyBinding::new(&primary("]"), panel::NextDraft, Some(context)),
            KeyBinding::new(&primary("y"), panel::ToggleHistory, Some(context)),
        ]);
    }
    bindings.extend([
        KeyBinding::new(
            "shift-enter",
            text_area::InsertNewline,
            Some("Panel > TextInput"),
        ),
        KeyBinding::new("backspace", text_area::Backspace, Some("TextInput")),
        KeyBinding::new("delete", text_area::Delete, Some("TextInput")),
        KeyBinding::new("left", text_area::Left, Some("TextInput")),
        KeyBinding::new("right", text_area::Right, Some("TextInput")),
        KeyBinding::new("shift-left", text_area::SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", text_area::SelectRight, Some("TextInput")),
        KeyBinding::new("up", text_area::Up, Some("TextInput")),
        KeyBinding::new("down", text_area::Down, Some("TextInput")),
        KeyBinding::new("shift-up", text_area::SelectUp, Some("TextInput")),
        KeyBinding::new("shift-down", text_area::SelectDown, Some("TextInput")),
        KeyBinding::new("home", text_area::Home, Some("TextInput")),
        KeyBinding::new("end", text_area::End, Some("TextInput")),
        KeyBinding::new(&primary("a"), text_area::SelectAll, Some("TextInput")),
        KeyBinding::new(&primary("v"), text_area::Paste, Some("TextInput")),
        KeyBinding::new(&primary("x"), text_area::Cut, Some("TextInput")),
    ]);
    #[cfg(target_os = "macos")]
    bindings.extend([
        KeyBinding::new("cmd-left", text_area::Home, Some("TextInput")),
        KeyBinding::new("cmd-right", text_area::End, Some("TextInput")),
    ]);
    cx.bind_keys(bindings);
}
