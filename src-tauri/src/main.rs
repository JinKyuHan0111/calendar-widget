#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod desktop;
mod google;

use google::{AccountInfo, ClientConfig, Google};
use serde::Serialize;
use serde_json::Value;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_window_state::StateFlags;

#[derive(Serialize)]
struct ClientConfigInfo {
    client_id: String,
    has_secret: bool,
    /// 실행 파일에 넣어 둔 클라이언트인지 (true면 설정 화면에서 입력칸을 숨긴다)
    embedded: bool,
}

#[tauri::command]
fn get_client_config(app: AppHandle) -> Option<ClientConfigInfo> {
    let embedded = google::embedded_config().is_some();
    google::load_config(&app).map(|c| ClientConfigInfo {
        has_secret: !c.client_secret.is_empty(),
        client_id: c.client_id,
        embedded,
    })
}

#[tauri::command]
async fn save_client_config(
    app: AppHandle,
    google: State<'_, Google>,
    client_id: String,
    client_secret: Option<String>,
) -> Result<(), String> {
    let client_id = client_id.trim().to_owned();
    if client_id.is_empty() {
        return Err("클라이언트 ID를 입력하세요.".into());
    }
    // 시크릿을 비워 두면 기존 값을 유지한다.
    let client_secret = match client_secret.map(|s| s.trim().to_owned()) {
        Some(s) if !s.is_empty() => s,
        _ => google::load_config(&app)
            .map(|c| c.client_secret)
            .unwrap_or_default(),
    };
    google::save_config(&app, &ClientConfig { client_id, client_secret })?;
    google.clear_cached_tokens().await;
    Ok(())
}

#[tauri::command]
fn list_accounts(app: AppHandle) -> Vec<AccountInfo> {
    google::list_accounts(&app)
}

#[tauri::command]
async fn sign_in(
    app: AppHandle,
    google: State<'_, Google>,
    login_hint: Option<String>,
) -> Result<AccountInfo, String> {
    google.sign_in(&app, login_hint).await
}

#[tauri::command]
async fn sign_out(app: AppHandle, google: State<'_, Google>, account: String) -> Result<(), String> {
    google.sign_out(&app, &account).await
}

#[tauri::command]
async fn list_calendars(
    app: AppHandle,
    google: State<'_, Google>,
    account: String,
) -> Result<Vec<Value>, String> {
    google.list_calendars(&app, &account).await
}

#[tauri::command]
async fn list_events(
    app: AppHandle,
    google: State<'_, Google>,
    account: String,
    calendar_ids: Vec<String>,
    time_min: String,
    time_max: String,
) -> Result<Vec<Value>, String> {
    google
        .list_events(&app, &account, &calendar_ids, &time_min, &time_max)
        .await
}

#[tauri::command]
async fn create_event(
    app: AppHandle,
    google: State<'_, Google>,
    account: String,
    calendar_id: String,
    event: Value,
) -> Result<Value, String> {
    google.create_event(&app, &account, &calendar_id, &event).await
}

#[tauri::command]
async fn update_event(
    app: AppHandle,
    google: State<'_, Google>,
    account: String,
    calendar_id: String,
    event_id: String,
    event: Value,
) -> Result<Value, String> {
    google
        .update_event(&app, &account, &calendar_id, &event_id, &event)
        .await
}

#[tauri::command]
async fn delete_event(
    app: AppHandle,
    google: State<'_, Google>,
    account: String,
    calendar_id: String,
    event_id: String,
) -> Result<(), String> {
    google
        .delete_event(&app, &account, &calendar_id, &event_id)
        .await
}

#[tauri::command]
fn set_pinned(window: WebviewWindow, pinned: bool) -> Result<(), String> {
    desktop::set_pinned(&window, pinned)
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    let launcher = app.autolaunch();
    if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    }
    .map_err(|e| e.to_string())
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle = MenuItem::with_id(app, "toggle", "보이기 / 숨기기", true, None::<&str>)?;
    let refresh = MenuItem::with_id(app, "refresh", "새로고침", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "설정", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "종료", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle, &refresh, &settings, &separator, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("캘린더 위젯")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "toggle" => {
                if let Some(w) = app.get_webview_window("main") {
                    if w.is_visible().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        show_main(app);
                    }
                }
            }
            "refresh" => {
                let _ = app.emit("refresh", ());
            }
            "settings" => {
                show_main(app);
                let _ = app.emit("open-settings", ());
            }
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

fn main() {
    tauri::Builder::default()
        // single-instance는 가장 먼저 등록해야 한다.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(StateFlags::POSITION | StateFlags::SIZE)
                .build(),
        )
        .manage(Google::new())
        .setup(|app| {
            create_tray(app.handle())?;
            if let Some(window) = app.get_webview_window("main") {
                if let Err(e) = desktop::keep_on_bottom(&window) {
                    eprintln!("keep_on_bottom failed: {e}");
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Alt+F4로 닫아도 종료하지 않고 숨긴다. 종료는 트레이 메뉴에서.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_client_config,
            save_client_config,
            list_accounts,
            sign_in,
            sign_out,
            list_calendars,
            list_events,
            create_event,
            update_event,
            delete_event,
            set_pinned,
            get_autostart,
            set_autostart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
