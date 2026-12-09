mod audio;
mod cli_models;
mod commands;
mod early;
mod db;
mod enhance;
mod export;
mod mem;
mod models;
mod paths;
mod state;
mod text;
mod vad;
mod whisper;

#[cfg(test)]
mod loadtest;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};
use tauri_plugin_global_shortcut::ShortcutState;

/// Bring the main window back to the foreground and hide the pill.
fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    if let Some(o) = app.get_webview_window("overlay") {
        let _ = o.hide();
    }
}

/// Bring the main window back maximized (from the pill's right-click menu).
fn maximize_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.maximize();
        let _ = w.set_focus();
    }
    if let Some(o) = app.get_webview_window("overlay") {
        let _ = o.hide();
    }
}

/// Hide the main window into the floating pill (shared by close + minimize).
fn hide_to_pill(window: &tauri::Window) {
    let _ = window.hide();
    if let Some(o) = window.app_handle().get_webview_window("overlay") {
        let _ = o.show();
    }
}

/// Flip between the main window and the floating pill (the configurable global
/// shortcut). Visible main folds into the pill; a hidden main comes back.
fn toggle_main_pill(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
            if let Some(o) = app.get_webview_window("overlay") {
                let _ = o.show();
            }
        } else {
            show_main(app);
        }
    }
}

use crate::db::Db;
use crate::paths::AppPaths;
use crate::state::AppState;

/// Build the tray context menu, ticking whichever output mode is active. Rebuilt
/// (not mutated) on every change so the checkmarks always reflect the setting.
fn build_tray_menu(app: &tauri::AppHandle, mode: &str) -> tauri::Result<Menu<tauri::Wry>> {
    use tauri::menu::{CheckMenuItem, PredefinedMenuItem};
    let show = MenuItem::with_id(app, "show", "Open EchoFlow", true, None::<&str>)?;
    let raw = CheckMenuItem::with_id(app, "mode_raw", "Raw text", true, mode == "raw", None::<&str>)?;
    let polish =
        CheckMenuItem::with_id(app, "mode_polish", "Clean writing", true, mode == "polish", None::<&str>)?;
    let prompt =
        CheckMenuItem::with_id(app, "mode_prompt", "Vibe engineer", true, mode == "prompt", None::<&str>)?;
    let translate_label = crate::commands::translate_menu_label(&app.state::<AppState>().settings.read());
    let translate = CheckMenuItem::with_id(
        app,
        "mode_translate",
        translate_label,
        true,
        mode == "translate",
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    Menu::with_items(app, &[&show, &sep1, &raw, &polish, &prompt, &translate, &sep2, &quit])
}

/// Rebuild the tray menu so its mode checkmarks match the current setting. Safe
/// to call from anywhere (tray click, UI settings save).
pub fn refresh_tray_menu(app: &tauri::AppHandle) {
    let mode = app.state::<AppState>().settings.read().output_mode.clone();
    if let Some(tray) = app.tray_by_id("main") {
        if let Ok(menu) = build_tray_menu(app, &mode) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

/// Apply an output mode chosen from the tray: persist it and tell the UI so the
/// header switcher stays in sync. Translate always targets English from the tray.
fn apply_output_mode(app: &tauri::AppHandle, mode: &str) {
    let state = app.state::<AppState>();
    let settings = {
        let mut s = state.settings.write();
        s.output_mode = mode.to_string();
        if mode == "translate" {
            s.translate_target = "English".to_string();
        }
        s.clone()
    };
    // Like set_model: never write defaults over a stored row we could not read.
    if state.settings_trusted() {
        let _ = state.db.save_settings(&settings);
    }
    refresh_tray_menu(app);
    let _ = app.emit("settings-changed", settings);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Log to a FILE in app-data, not just stderr: the release exe is a Windows
    // GUI app with no console, so stderr logging is invisible exactly where we
    // need it most (diagnosing issues on the user's machine). Appended, not
    // truncated: a second launch (refused by the single-instance plugin below)
    // must not wipe the running app's log. Restarted past 4 MB so it stays small;
    // stderr still works for dev runs.
    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    let data_dir = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let log_path = data_dir.join("com.voiceapp.beta").join("echoflow.log");
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let too_big = std::fs::metadata(&log_path).is_ok_and(|m| m.len() > 4 * 1024 * 1024);
    let file = if too_big {
        std::fs::File::create(&log_path)
    } else {
        std::fs::OpenOptions::new().create(true).append(true).open(&log_path)
    };
    if let Ok(file) = file {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    builder.try_init().ok();
    log::info!("EchoFlow starting (v{})", env!("CARGO_PKG_VERSION"));

    let builder = tauri::Builder::default();
    // First, so a second launch (Start menu while we sit in the tray) only
    // brings this window forward instead of fighting over hotkeys, DB and mic.
    // Release builds only: dev shares the release identifier, and the lock would
    // make `tauri dev` exit into the installed app.
    #[cfg(not(debug_assertions))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        log::info!("second launch refused; showing the running app");
        show_main(app);
    }));
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let (mode, recording, busy, ptt_key, toggle_key, cancel_key) = {
                        let state = app.state::<AppState>();
                        let s = state.settings.read();
                        (
                            s.capture_mode.clone(),
                            state.is_recording(),
                            state.is_busy(),
                            s.ptt_hotkey.clone(),
                            s.toggle_hotkey.clone(),
                            s.cancel_hotkey.clone(),
                        )
                    };
                    // Both shortcuts arrive through this one handler; match the
                    // fired accelerator against the configured strings to dispatch.
                    let fired = |key: &str| {
                        key.parse::<tauri_plugin_global_shortcut::Shortcut>()
                            .map(|sc| &sc == shortcut)
                            .unwrap_or(false)
                    };

                    // Window <-> pill toggle: act once, on press.
                    if fired(&toggle_key) {
                        if event.state() == ShortcutState::Pressed {
                            toggle_main_pill(app);
                        }
                        return;
                    }

                    // Cancel key: registered only while a take is live (see
                    // commands::spawn_cancel_key_guard). This handler runs under
                    // the plugin's lock, so nothing here may call the plugin.
                    if fired(&cancel_key) && !fired(&ptt_key) {
                        if event.state() == ShortcutState::Pressed {
                            commands::discard_take(app, app.state::<AppState>().inner());
                        }
                        return;
                    }

                    // Push-to-talk / toggle-record.
                    if fired(&ptt_key) {
                        match event.state() {
                            ShortcutState::Pressed => {
                                if mode == "toggle" {
                                    // Debounce an accidental double-tap so the second
                                    // press can't immediately restart after a stop.
                                    if !app
                                        .state::<AppState>()
                                        .toggle_allowed(std::time::Duration::from_millis(350))
                                    {
                                        return;
                                    }
                                    if recording {
                                        stop_and_notify(app, true);
                                    } else if !busy {
                                        start_and_notify(app);
                                    }
                                    // busy (still transcribing): ignore the press —
                                    // there is nothing to start or stop yet.
                                } else if !recording && !busy {
                                    // hold / push-to-talk: press starts
                                    start_and_notify(app);
                                }
                            }
                            ShortcutState::Released => {
                                if mode == "hold" && recording {
                                    stop_and_notify(app, true);
                                }
                            }
                        }
                    }
                })
                .build(),
        )
        // Main window: the X button and the OS minimize button both fold the app
        // into the floating pill (and tray) instead of closing or sitting on the
        // taskbar. The pill, the tray, or "Maximize" bring it back.
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    hide_to_pill(window);
                }
                tauri::WindowEvent::Resized(_) => {
                    if let Ok(true) = window.is_minimized() {
                        // Clear the minimized state so a later show() restores cleanly,
                        // then hide off the taskbar and pop the pill.
                        let _ = window.unminimize();
                        hide_to_pill(window);
                    }
                }
                _ => {}
            }
        })
        // Pill right-click menu (ids set in commands::show_pill_menu). The
        // pill_mode_* items switch output mode and reuse the same apply path as
        // the tray, so the header switcher and tray ticks stay in sync.
        .on_menu_event(|app, event| match event.id.as_ref() {
            "pill_open" => show_main(app),
            "pill_max" => maximize_main(app),
            "pill_quit" => app.exit(0),
            "pill_mode_raw" => apply_output_mode(app, "raw"),
            "pill_mode_polish" => apply_output_mode(app, "polish"),
            "pill_mode_prompt" => apply_output_mode(app, "prompt"),
            "pill_mode_translate" => apply_output_mode(app, "translate"),
            _ => {}
        })
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("voice-app"));
            let paths = AppPaths::new(data_dir).map_err(|e| e.to_string())?;
            let db = Db::open(&paths.db_path).map_err(|e| e.to_string())?;
            let (settings, settings_ok) = db.load_settings();
            let hotkey = settings.ptt_hotkey.clone();
            let toggle_hotkey = settings.toggle_hotkey.clone();

            app.manage(AppState::new(paths, db, settings, settings_ok));

            // "Always run as administrator": relaunch elevated before any UI
            // work. On success the elevated instance takes over and this one
            // exits; if the UAC prompt is declined we just continue unelevated.
            #[cfg(windows)]
            {
                let want_admin = app.state::<AppState>().settings.read().always_admin;
                if want_admin && !commands::is_elevated() {
                    match commands::relaunch_as_admin(app.handle().clone()) {
                        Ok(()) => return Ok(()), // elevated instance starting; we exit
                        Err(e) => log::warn!("always-admin relaunch skipped: {e}"),
                    }
                }
            }

            let _ = commands::register_shortcuts(app.handle(), &hotkey, &toggle_hotkey);

            // Enforce the retention policy on launch too; the idle monitor below
            // keeps enforcing it while the app stays open.
            commands::purge_expired(app.state::<AppState>().inner());

            // Park the floating overlay pill at bottom-center of the primary screen.
            if let Some(overlay) = app.get_webview_window("overlay") {
                if let Ok(Some(mon)) = overlay.primary_monitor() {
                    let sf = mon.scale_factor();
                    let sz = mon.size();
                    let sw = sz.width as f64 / sf;
                    let sh = sz.height as f64 / sf;
                    let _ = overlay
                        .set_position(tauri::LogicalPosition::new((sw - 150.0) / 2.0, sh - 96.0));
                }
            }

            // Real Windows 11 material (Mica) behind the glass UI. The webview
            // body is slightly translucent (index.css) so this living backdrop
            // shows through. Best-effort: a no-op on OS versions without it.
            #[cfg(target_os = "windows")]
            if let Some(main) = app.get_webview_window("main") {
                use tauri::window::{Effect, EffectsBuilder};
                let _ = main.set_effects(EffectsBuilder::new().effect(Effect::Mica).build());
            }

            // Tray icon: the app keeps living here when minimized to the pill,
            // so it stays off the taskbar but is one click away. Right-click also
            // switches output mode (raw / clean / prompt / translate) without
            // opening the window.
            let mode = app.state::<AppState>().settings.read().output_mode.clone();
            let menu = build_tray_menu(app.handle(), &mode)?;
            let mut tray = TrayIconBuilder::with_id("main")
                .tooltip("EchoFlow")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => show_main(app),
                    "quit" => app.exit(0),
                    "mode_raw" => apply_output_mode(app, "raw"),
                    "mode_polish" => apply_output_mode(app, "polish"),
                    "mode_prompt" => apply_output_mode(app, "prompt"),
                    "mode_translate" => apply_output_mode(app, "translate"),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray = tray.icon(icon);
            }
            let _ = tray.build(app)?;

            // Warm up the model off the UI thread so the first dictation is fast.
            let warm = app.handle().clone();
            std::thread::spawn(move || warm.state::<AppState>().warmup());

            // Idle monitor, once a minute: free the model from RAM after the
            // configured idle window, and apply the retention window. The app
            // lives in the tray for days, so a launch-only purge never ran.
            let idle = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                let st = idle.state::<AppState>();
                let mins = st.settings.read().idle_unload_minutes;
                if mins > 0 {
                    st.maybe_unload_idle(std::time::Duration::from_secs((mins as u64) * 60));
                }
                let purged = commands::purge_expired(st.inner());
                if !purged.is_empty() {
                    let _ = idle.emit("history-changed", &purged);
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_input_devices,
            commands::is_recording,
            commands::get_level,
            commands::start_recording,
            commands::stop_recording,
            commands::cancel_recording,
            commands::cancel_transcription,
            commands::list_recordings,
            commands::get_recording,
            commands::delete_recording,
            commands::set_pinned,
            commands::clear_recordings,
            commands::save_prompt,
            commands::list_prompts,
            commands::delete_prompt,
            commands::export_recording,
            commands::get_settings,
            commands::cli_models,
            commands::update_settings,
            commands::list_models,
            commands::download_model,
            commands::delete_model,
            commands::set_model,
            commands::get_usage,
            commands::reset_usage,
            commands::app_status,
            commands::is_elevated,
            commands::relaunch_as_admin,
            commands::show_pill_menu,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Start capture from the global hotkey and tell the UI (for sound + state).
fn start_and_notify(app: &tauri::AppHandle) {
    log::info!("hotkey: start recording");
    let state = app.state::<AppState>();
    match commands::begin_recording(state.inner(), None) {
        Ok(()) => {
            commands::spawn_silence_guard(app.clone(), true);
            commands::spawn_cancel_key_guard(app.clone());
            commands::prepare_while_recording(app);
            let _ = app.emit("rec-started", ());
        }
        Err(e) => {
            log::warn!("hotkey: start failed: {e}");
            let _ = app.emit("rec-error", e);
        }
    }
}

/// Stop capture from the global hotkey, then transcribe + type on a worker
/// thread so the hotkey handler returns immediately.
pub(crate) fn stop_and_notify(app: &tauri::AppHandle, inject: bool) {
    log::info!("hotkey: stop -> transcribe + auto-type");
    let _ = app.emit("rec-stopped", ());
    let app2 = app.clone();
    std::thread::spawn(move || {
        let state = app2.state::<AppState>();
        match commands::end_recording(state.inner(), inject) {
            Ok(Some(res)) => {
                log::info!("hotkey: result ({}) '{}'", res.language, res.full_text);
                let _ = app2.emit("dictation-result", res);
            }
            Ok(None) => {
                // Quiet discard: either nothing was said, or the user hit cancel
                // mid-transcription. The reason drives which notice the UI shows.
                let reason = if state.transcribe_canceled() { "user" } else { "no-speech" };
                log::info!("hotkey: discarded ({reason})");
                let _ = app2.emit("rec-canceled", reason);
            }
            Err(e) if e == commands::WRONG_LANGUAGE => {
                log::info!("hotkey: discarded (wrong language)");
                let _ = app2.emit("rec-canceled", "wrong-language");
            }
            // A second stop racing the first (mic lost, then the key released):
            // the take is already being handled, nothing to report.
            Err(e) if e == "not recording" => log::info!("hotkey: stop ignored, take already ending"),
            Err(e) => {
                log::warn!("hotkey: transcribe failed: {e}");
                let _ = app2.emit("rec-error", e);
            }
        }
    });
}
