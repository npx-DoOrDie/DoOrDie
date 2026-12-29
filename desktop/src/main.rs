//! The web client of doordie in a window of its own.
//!
//! The app has no logic: the command line program beside it serves the page and does the runs. So
//! they go on when the window is closed, and even when the app is.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::NewWindowResponse;
use tauri::{Manager, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_opener::OpenerExt;

type App = tauri::AppHandle;
type Error = Box<dyn std::error::Error>;

const WINDOW: &str = "main";
const TRAY: &str = "tray";

/// Programs such as Docker, which apps do not find: only a shell knows all of the user's `PATH`.
fn search_path() -> std::ffi::OsString {
    let known = std::env::var_os("PATH").unwrap_or_default();
    let mut folders: Vec<PathBuf> = std::env::split_paths(&known).collect();
    if cfg!(unix) {
        folders.extend(["/usr/local/bin", "/opt/homebrew/bin"].map(PathBuf::from));
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            folders
                .extend([".docker/bin", ".orbstack/bin", ".local/bin"].map(|dir| home.join(dir)));
        }
    }
    std::env::join_paths(folders).unwrap_or(known)
}

/// Asks the command line program beside the app, and returns what it prints.
fn ask(option: &str) -> Result<String, Error> {
    let own = std::env::current_exe()?;
    let program = own.with_file_name(format!("doordie{}", std::env::consts::EXE_SUFFIX));
    let mut command = Command::new(program);
    command.arg(option).env("PATH", search_path()).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

/// Makes sure that the server is there, and returns the address of the page.
fn address() -> Result<Url, Error> {
    Ok(Url::parse(&ask("--serve")?)?)
}

/// Stops all tasks with their containers and the server, and then the app.
fn stop_and_quit(app: &App) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(tray) = app.tray_by_id(TRAY) {
            let _ = tray.set_tooltip(Some("doordie stops all tasks"));
        }
        match ask("--quit") {
            Ok(_) => app.exit(0),
            // The window shows which task is still at work.
            Err(error) => {
                eprintln!("doordie: {error}");
                open(&app);
            }
        }
    });
}

/// Pages of others belong into the browser.
fn open_outside(app: &App, url: &Url) {
    if ["http", "https"].contains(&url.scheme()) {
        let _ = app.opener().open_url(url.as_str(), None::<&str>);
    }
}

fn open_window(app: &App) -> Result<(), Error> {
    // Asked every time, as the server leaves when nobody has needed it for a while.
    let address = address();
    #[cfg(target_os = "macos")]
    app.set_dock_visibility(true)?;
    if let Some(window) = app.get_webview_window(WINDOW) {
        // Its page may be the one about an error, or that of a server at another port.
        match address {
            Ok(url) if window.url()?.origin() == url.origin() => {
                window.show()?;
                window.unminimize()?;
                window.set_focus()?;
                return Ok(());
            }
            _ => window.destroy()?,
        }
    }
    let (page, script) = match address {
        Ok(url) => (WebviewUrl::External(url), String::new()),
        Err(error) => {
            let error = serde_json::to_string(&error.to_string())?;
            let show = format!("document.querySelector('p').textContent = {error}");
            let script = format!("addEventListener('DOMContentLoaded', () => {{ {show} }})");
            (WebviewUrl::App("index.html".into()), script)
        }
    };
    let (browser, opener) = (app.clone(), app.clone());
    WebviewWindowBuilder::new(app, WINDOW, page)
        .title("doordie")
        .inner_size(1180.0, 780.0)
        .min_inner_size(400.0, 480.0)
        .center()
        .initialization_script(script)
        .on_navigation(move |url| {
            let own = matches!(url.host_str(), Some("localhost" | "tauri.localhost"));
            if !own {
                open_outside(&browser, url);
            }
            own
        })
        .on_new_window(move |url, _| {
            open_outside(&opener, &url);
            NewWindowResponse::Deny
        })
        // The page tells there how many tasks are at work and whether one needs the user.
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(&title);
            if let Some(tray) = window.app_handle().tray_by_id(TRAY) {
                let _ = tray.set_tooltip(Some(&title));
            }
        })
        .build()?;
    Ok(())
}

/// Opens the window without holding up the main thread, which has to go on meanwhile.
fn open(app: &App) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(error) = open_window(&app) {
            eprintln!("doordie: {error}");
        }
    });
}

fn add_tray(app: &App) -> Result<(), Error> {
    let menu = Menu::with_items(
        app,
        &[
            &MenuItem::with_id(app, "open", "Open doordie", true, None::<&str>)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Quit, tasks go on", true, None::<&str>)?,
            &MenuItem::with_id(app, "stop", "Stop all tasks and quit", true, None::<&str>)?,
        ],
    )?;
    let mac = cfg!(target_os = "macos");
    let tray = TrayIconBuilder::with_id(TRAY);
    let tray = if mac {
        // The menu bar colors it.
        tray.icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
    } else {
        tray.icon(Image::from_bytes(include_bytes!("../icons/32x32.png"))?)
    };
    tray.tooltip("doordie")
        .menu(&menu)
        .show_menu_on_left_click(mac)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => open(app),
            "quit" => app.exit(0),
            "stop" => stop_and_quit(app),
            _ => {}
        })
        .on_tray_icon_event(move |tray, event| {
            let click = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            );
            if click && !mac {
                open(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn main() {
    let app = tauri::Builder::default()
        .runtime(tauri_runtime_wry::Wry::default())
        // First, so that a second start does nothing but show the window of the first.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| open(app)))
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            add_tray(app.handle())?;
            open(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing leaves the app in the menu bar or in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                #[cfg(target_os = "macos")]
                let _ = window.app_handle().set_dock_visibility(false);
            }
        })
        .build(tauri::generate_context!())
        .expect("the app can't be built");
    app.run(|_app, _event| {
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Reopen { .. } = _event {
            open(_app);
        }
    });
}
