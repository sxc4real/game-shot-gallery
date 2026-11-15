#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod covers;
mod db;
mod http;
mod scan;
mod state;
mod textkey;
mod thumbs;
mod util;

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

            // HTTP 服务（前端零改动，加载 http://127.0.0.1:8787/）
            let st = state.clone();
            tauri::async_runtime::spawn(async move {
                http::serve(handle, st).await;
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

            // 启动即增量扫描
            scan::start(state.clone());

            // 端口就绪探测：15ms × 200 次；连通后导航到画廊页，避免闪现连接拒绝错误页
            let w = app.get_webview_window("main").unwrap();
            std::thread::spawn(move || {
                let mut ready = false;
                for _ in 0..200 {
                    if std::net::TcpStream::connect("127.0.0.1:8787").is_ok() {
                        ready = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
                if !ready {
                    eprintln!("[!] HTTP 服务未就绪（8787 端口被占用？）");
                }
                let _ = w.eval("window.location.replace('http://127.0.0.1:8787/')");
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
                // 用户已经选择过「最小化到托盘」：后续关闭直接隐藏，不再询问
                if st.inner().config.read().unwrap().tray_on_close {
                    let _ = window.hide();
                    return;
                }
                // 由前端弹出应用内深色玻璃确认框；退出/托盘/取消走 /api/app/close
                if let Some(wv) = window.app_handle().get_webview_window("main") {
                    let _ = wv.eval("window.__showExitConfirm && window.__showExitConfirm()");
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
