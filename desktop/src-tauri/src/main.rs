#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod covers;
mod db;
mod http;
mod scan;
mod state;
mod textkey;
mod thumbs;
mod util;
mod watcher;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIconBuilder, TrayIconEvent};
use tauri::Manager;

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn main() {
    let state = state::init();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .manage(state.clone())
        .setup(move |app| {
            let handle = app.handle().clone();
            *state.app.write().unwrap() = Some(handle.clone());

            // HTTP 服务（优先 8787，被占用时自动回退随机空闲端口）
            let (port_tx, port_rx) = std::sync::mpsc::channel::<u16>();
            let st = state.clone();
            tauri::async_runtime::spawn(async move {
                http::serve(handle, st, port_tx).await;
            });

            // 托盘
            let show = MenuItem::with_id(app, "show", "显示画廊", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let rescan = MenuItem::with_id(app, "rescan", "重新扫描", true, None::<&str>)?;
            let covers = MenuItem::with_id(app, "covers", "抓取封面", true, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show, &sep1, &rescan, &covers, &sep2, &quit])?;
            TrayIconBuilder::with_id("main-tray")
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("游戏截图画廊")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| {
                    let st = app.state::<state::AppState>();
                    match event.id().as_ref() {
                        "show" => show_main(app),
                        "rescan" => {
                            scan::start(st.inner().clone());
                        }
                        "covers" => {
                            covers::start_refetch(st.inner().clone());
                        }
                        "quit" => app.exit(0),
                        _ => {}
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::DoubleClick { .. } = event {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;

            // 启动即增量扫描 + 后台文件夹实时监听
            scan::start(state.clone());
            watcher::start(state.clone());

            // 等待 HTTP 服务绑定端口后直接导航，避免盲等与端口写死冲突
            let w = app.get_webview_window("main").unwrap();
            std::thread::spawn(move || {
                match port_rx.recv_timeout(std::time::Duration::from_secs(5)) {
                    Ok(port) => {
                        if let Ok(url) = format!("http://127.0.0.1:{port}/").parse::<tauri::Url>() {
                            if let Err(e) = w.navigate(url) {
                                eprintln!("[!] 导航失败: {e}");
                            }
                        }
                    }
                    Err(_) => {
                        eprintln!("[!] HTTP 服务未能在 5s 内就绪");
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
                let _ = w.center();
                let _ = w.show();
                let _ = w.set_focus();
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let st = window.app_handle().state::<state::AppState>();
                let action = st
                    .inner()
                    .config
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .resolved_close_action()
                    .to_string();
                match action.as_str() {
                    "tray" => {
                        let _ = window.hide();
                    }
                    "quit" => {
                        window.app_handle().exit(0);
                    }
                    _ => {
                        // 由前端弹出应用内深色玻璃确认框；退出/托盘/取消走 /api/app/close
                        if let Some(wv) = window.app_handle().get_webview_window("main") {
                            let _ = wv.eval("window.__showExitConfirm && window.__showExitConfirm()");
                        }
                    }
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
