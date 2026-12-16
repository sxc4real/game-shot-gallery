//! HTTP 层：axum 路由，1:1 对齐 server.py 的 Handler（前端零改动）
use crate::state::AppState;
use crate::thumbs::GameLoc;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use tauri::Manager;
use tokio_util::io::ReaderStream;

#[derive(Clone)]
struct GuardCtx {
    port: u16,
    token: String,
}

fn has_cookie(headers: &axum::http::HeaderMap, name: &str, expected: &str) -> bool {
    let Some(raw) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    raw.split(';').any(|part| {
        let mut kv = part.trim().splitn(2, '=');
        matches!((kv.next(), kv.next()), (Some(k), Some(v)) if k.trim() == name && v.trim() == expected)
    })
}

fn check_guard(ctx: &GuardCtx, headers: &axum::http::HeaderMap, path: &str) -> Result<(), &'static str> {
    let expected_host_ip = format!("127.0.0.1:{}", ctx.port);
    let expected_host_lh = format!("localhost:{}", ctx.port);

    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        if !host.eq_ignore_ascii_case(&expected_host_ip)
            && !host.eq_ignore_ascii_case(&expected_host_lh)
        {
            return Err("forbidden host");
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let o1 = format!("http://{expected_host_ip}");
        let o2 = format!("http://{expected_host_lh}");
        if !origin.eq_ignore_ascii_case(&o1) && !origin.eq_ignore_ascii_case(&o2) {
            return Err("forbidden origin");
        }
    }
    if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        let is_top_doc_nav = matches!(path, "/" | "/index.html")
            && headers.get("sec-fetch-mode").and_then(|v| v.to_str().ok()) == Some("navigate")
            && headers.get("sec-fetch-dest").and_then(|v| v.to_str().ok()) == Some("document");
        if sfs != "same-origin" && sfs != "none" && !is_top_doc_nav {
            return Err("forbidden fetch site");
        }
    }

    let needs_token = path.starts_with("/api/")
        || matches!(path, "/thumb" | "/image" | "/cover");
    if needs_token {
        let hdr_ok = headers
            .get("x-gsg-token")
            .and_then(|v| v.to_str().ok())
            .map(|t| t == ctx.token)
            .unwrap_or(false);
        let cookie_ok = has_cookie(headers, "gsg_token", &ctx.token);
        if !hdr_ok && !cookie_ok {
            return Err("unauthorized");
        }
    }
    Ok(())
}

async fn guard_layer(
    State(ctx): State<GuardCtx>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if let Err(msg) = check_guard(&ctx, req.headers(), req.uri().path()) {
        return err_json(StatusCode::FORBIDDEN, msg);
    }
    next.run(req).await
}

// ---------------------------------------------------------------- 基础工具
fn bytes_response(mime: &str, blob: Vec<u8>, cache: bool) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CACHE_CONTROL,
            if cache {
                HeaderValue::from_static("public, max-age=604800, immutable")
            } else {
                HeaderValue::from_static("no-store")
            },
        )
        .body(axum::body::Body::from(blob))
        .unwrap()
}

fn json_response(status: StatusCode, v: serde_json::Value) -> Response {
    (status, Json(v)).into_response()
}

fn err_json(status: StatusCode, msg: &str) -> Response {
    json_response(status, json!({ "error": msg }))
}

async fn cache_layer(req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let mut res = next.run(req).await;
    if !res.headers().contains_key(header::CACHE_CONTROL) {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

fn mime_by_ext(p: &Path) -> &'static str {
    match p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// 把 query 里的路径解析并校验必须位于配置根目录之内（防穿越）
pub fn safe_image_path(state: &AppState, raw: &str) -> Option<PathBuf> {
    let decoded = percent_decode(raw);
    let p = PathBuf::from(decoded);
    if !p.is_file() {
        return None;
    }
    let rp = p.canonicalize().ok()?;
    let rp_l = crate::util::norm_lower(&rp);
    let roots = state.config.read().unwrap().roots.clone();
    for root in &roots {
        if let Ok(rc) = Path::new(root).canonicalize() {
            let mut rc_l = crate::util::norm_lower(&rc);
            rc_l.push('\\');
            if rp_l.starts_with(rc_l.as_str()) {
                return Some(rp);
            }
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .to_string()
}

// ---------------------------------------------------------------- 静态资源
const INDEX_HTML: &[u8] = include_bytes!("../../../static/index.html");
const APP_JS: &[u8] = include_bytes!("../../../static/app.js");
const DOTFIELD_JS: &[u8] = include_bytes!("../../../static/dotfield.js");
const STYLE_CSS: &[u8] = include_bytes!("../../../static/style.css");
const FAVICON_SVG: &[u8] = include_bytes!("../../../static/favicon.svg");

fn static_file(state: &AppState, name: &str, mime: &str, embedded: &'static [u8]) -> Response {
    if let Some(dir) = &state.static_dir {
        if let Ok(b) = std::fs::read(dir.join(name)) {
            return bytes_response(mime, b, false);
        }
    }
    bytes_response(mime, embedded.to_vec(), false)
}

async fn index_handler(State(st): State<AppState>) -> Response {
    let raw = if let Some(dir) = &st.static_dir {
        std::fs::read(dir.join("index.html")).unwrap_or_else(|_| INDEX_HTML.to_vec())
    } else {
        INDEX_HTML.to_vec()
    };
    let html = String::from_utf8_lossy(&raw).replacen(
        "<head>",
        &format!("<head>\n<meta name=\"gsg-token\" content=\"{}\">", st.token),
        1,
    );
    let mut res = bytes_response("text/html; charset=utf-8", html.into_bytes(), false);
    res.headers_mut().insert(
        header::HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    if let Ok(cookie) = HeaderValue::from_str(&format!(
        "gsg_token={}; HttpOnly; SameSite=Strict; Path=/",
        st.token
    )) {
        res.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    res
}
async fn appjs_handler(State(st): State<AppState>) -> Response {
    static_file(&st, "app.js", "text/javascript; charset=utf-8", APP_JS)
}
async fn dotfieldjs_handler(State(st): State<AppState>) -> Response {
    static_file(&st, "dotfield.js", "text/javascript; charset=utf-8", DOTFIELD_JS)
}
async fn style_handler(State(st): State<AppState>) -> Response {
    static_file(&st, "style.css", "text/css; charset=utf-8", STYLE_CSS)
}
async fn favicon_handler(State(st): State<AppState>) -> Response {
    static_file(&st, "favicon.svg", "image/svg+xml", FAVICON_SVG)
}

// ---------------------------------------------------------------- 业务 API
async fn api_games(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let sort = q.get("sort").cloned().unwrap_or_else(|| "time".into());
    let items = tauri::async_runtime::spawn_blocking(move || {
        let mut games = {
            let conn = st.lock_db();
            crate::db::games(&conn)
        };
        let pinned_set: HashSet<String> = st
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .pinned_games
            .iter()
            .cloned()
            .collect();
        if sort == "name" {
            games.sort_by(|a, b| {
                let pa = pinned_set.contains(&a.name);
                let pb = pinned_set.contains(&b.name);
                pb.cmp(&pa).then_with(|| {
                    crate::textkey::pinyin_key(&a.name).cmp(&crate::textkey::pinyin_key(&b.name))
                })
            });
        } else {
            games.sort_by(|a, b| {
                let pa = pinned_set.contains(&a.name);
                let pb = pinned_set.contains(&b.name);
                let ka = (a.last_at.clone().unwrap_or_default(), a.name.clone());
                let kb = (b.last_at.clone().unwrap_or_default(), b.name.clone());
                pb.cmp(&pa).then_with(|| kb.cmp(&ka))
            });
        }
        // 封面版本号：封面文件 mtime（无文件为 0），前端用它做缓存击穿
        games
            .iter()
            .map(|g| {
                let cover_t = crate::thumbs::cover_manual(&st, &g.name)
                    .and_then(|p| std::fs::metadata(&p).ok())
                    .map(|m| crate::util::secs(&m))
                    .unwrap_or_else(|| {
                        std::fs::metadata(
                            st.covers_dir()
                                .join(format!("{}.jpg", crate::covers::cover_hash(&g.name))),
                        )
                        .ok()
                        .map(|m| crate::util::secs(&m))
                        .unwrap_or(0.0)
                    });
                json!({
                    "name": g.name, "count": g.count, "fav_count": g.fav_count,
                    "last_at": g.last_at, "cover_t": cover_t,
                    "pinned": pinned_set.contains(&g.name),
                })
            })
            .collect::<Vec<serde_json::Value>>()
    })
    .await
    .unwrap_or_default();
    Json(json!({ "games": items })).into_response()
}

async fn api_shots(
    State(st): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let sort = q.get("sort").cloned().unwrap_or_else(|| "time".into());
    let fav_only = q.get("fav").map(|v| v == "1").unwrap_or(false);
    let name2 = name.clone();
    let shots = tauri::async_runtime::spawn_blocking(move || {
        let mut shots = {
            let conn = st.lock_db();
            crate::db::shots_of_game(&conn, &name2)
        };
        if fav_only {
            shots.retain(|s| s.fav == 1);
        }
        if sort == "name" {
            shots.sort_by(|a, b| {
                let fa = crate::textkey::natural_key(&file_name_of(&a.path));
                let fb = crate::textkey::natural_key(&file_name_of(&b.path));
                fa.cmp(&fb)
            });
        } else {
            shots.sort_by(|a, b| {
                let ta = a.taken_at.clone().unwrap_or_default();
                let tb = b.taken_at.clone().unwrap_or_default();
                tb.cmp(&ta).then(b.mtime.total_cmp(&a.mtime))
            });
        }
        shots
    })
    .await
    .unwrap_or_default();
    Json(json!({ "game": name, "shots": shots })).into_response()
}

fn file_name_of(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.to_string())
}

async fn api_favorites(State(st): State<AppState>) -> Response {
    let shots = tauri::async_runtime::spawn_blocking(move || {
        let mut shots = {
            let conn = st.lock_db();
            crate::db::favorites(&conn)
        };
        shots.sort_by(|a, b| {
            let ta = a.taken_at.clone().unwrap_or_default();
            let tb = b.taken_at.clone().unwrap_or_default();
            tb.cmp(&ta).then(b.mtime.total_cmp(&a.mtime))
        });
        shots
    })
    .await
    .unwrap_or_default();
    Json(json!({ "shots": shots })).into_response()
}

async fn api_on_this_day(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let summary = q.get("summary").map(|v| v == "1").unwrap_or(false);
    let req_mode = q.get("mode").map(|s| s.as_str()).unwrap_or("auto").to_string();
    let payload = tauri::async_runtime::spawn_blocking(move || {
        let now = chrono::Local::now();
        let cur_year = now.format("%Y").to_string();
        let mm_dd = now.format("%m-%d").to_string();
        let mm = now.format("%m").to_string();
        let date_label = now.format("%-m月%-d日").to_string();
        let month_label = now.format("%-m月").to_string();

        let conn = st.lock_db();
        let (day_count, month_count) = crate::db::on_this_day_counts(&conn, &mm_dd, &mm, &cur_year);
        if summary {
            return json!({
                "date": mm_dd,
                "date_label": date_label,
                "month_label": month_label,
                "year": cur_year,
                "day_count": day_count,
                "month_count": month_count,
            });
        }

        let effective_mode = match req_mode.as_str() {
            "day" => "day",
            "month" => "month",
            _ => if day_count > 0 { "day" } else { "month" },
        };
        let shots = if effective_mode == "day" {
            crate::db::on_this_day(&conn, &mm_dd, &cur_year)
        } else {
            crate::db::on_this_month(&conn, &mm, &cur_year)
        };
        json!({
            "date": mm_dd,
            "date_label": date_label,
            "month_label": month_label,
            "year": cur_year,
            "mode": effective_mode,
            "day_count": day_count,
            "month_count": month_count,
            "shots": shots,
        })
    })
    .await
    .unwrap_or_else(|_| json!({ "shots": [], "day_count": 0, "month_count": 0, "mode": "day" }));
    Json(payload).into_response()
}

async fn api_fav(State(st): State<AppState>, Json(body): Json<serde_json::Value>) -> Response {
    let Some(raw) = body.get("path").and_then(|v| v.as_str()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing path");
    };
    let decoded = percent_decode(raw);
    // 前端 toggleFav 发的是数字 0/1（s.fav 来自 API 的 i64），兼容布尔与数字
    let fav = match body.get("fav") {
        Some(serde_json::Value::Bool(b)) => i64::from(*b),
        Some(serde_json::Value::Number(n)) => i64::from(n.as_i64().unwrap_or(0) != 0),
        _ => 0,
    };
    let allowed = tauri::async_runtime::spawn_blocking(move || {
        if safe_image_path(&st, &decoded).is_none() {
            return false;
        }
        let conn = st.lock_db();
        // 注意：用解码后的原始路径更新（库内存的是 walkdir 普通路径，canonicalize 会带 \\?\ 前缀导致匹配 0 行）
        crate::db::set_fav(&conn, &decoded, fav);
        true
    })
    .await
    .unwrap_or(false);
    if !allowed {
        return err_json(StatusCode::FORBIDDEN, "not allowed");
    }
    Json(json!({ "ok": true, "fav": fav == 1 })).into_response()
}

async fn api_get_settings(State(st): State<AppState>) -> Response {
    let cfg = st.config.read().unwrap_or_else(|e| e.into_inner()).clone();
    let home_mode = if cfg.home_mode == "grid" { "grid" } else { "sphere" };
    let close_action = cfg.resolved_close_action().to_string();
    let roots_for_check = cfg.roots.clone();
    let missing_roots = tauri::async_runtime::spawn_blocking(move || {
        roots_for_check
            .into_iter()
            .filter(|r| !std::path::Path::new(r).is_dir())
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Json(json!({
        "roots": cfg.roots,
        "missing_roots": missing_roots,
        "sgdb_key": cfg.sgdb_key,
        "tray_on_close": close_action == "tray",
        "close_action": close_action,
        "home_mode": home_mode,
        "ignored_games": cfg.ignored_games,
        "pinned_games": cfg.pinned_games,
    }))
    .into_response()
}

async fn api_save_settings(
    State(st): State<AppState>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    let mut roots_changed = false;
    st.update_config(|cfg| {
        if let Some(roots) = body.get("roots").and_then(|v| v.as_array()) {
            let next: Vec<String> = roots
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if next != cfg.roots {
                roots_changed = true;
                cfg.roots = next;
            }
        }
        if let Some(key) = body.get("sgdb_key").and_then(|v| v.as_str()) {
            cfg.sgdb_key = key.trim().to_string();
        }
        if let Some(action) = body.get("close_action").and_then(|v| v.as_str()) {
            if matches!(action, "ask" | "tray" | "quit") {
                cfg.close_action = action.to_string();
                cfg.tray_on_close = action == "tray";
            }
        } else if let Some(tray) = body.get("tray_on_close").and_then(|v| v.as_bool()) {
            cfg.tray_on_close = tray;
            cfg.close_action = if tray { "tray" } else { "ask" }.to_string();
        }
        if let Some(mode) = body.get("home_mode").and_then(|v| v.as_str()) {
            if matches!(mode, "sphere" | "grid") {
                cfg.home_mode = mode.to_string();
            }
        }
    });
    if roots_changed {
        st.bump_watcher_gen();
    }
    Json(json!({ "ok": true })).into_response()
}

async fn api_scan(State(st): State<AppState>) -> Response {
    Json(json!({ "ok": crate::scan::start(st) })).into_response()
}

async fn api_scan_status(State(st): State<AppState>) -> Response {
    let mut s = st.scan.lock().unwrap_or_else(|e| e.into_inner()).to_json();
    if let Some(obj) = s.as_object_mut() {
        obj.insert("revision".to_string(), json!(st.revision()));
    }
    Json(s).into_response()
}

async fn api_cover_status(State(st): State<AppState>) -> Response {
    let c = st.cover.lock().unwrap().to_json();
    Json(c).into_response()
}

async fn api_covers_refetch(State(st): State<AppState>) -> Response {
    Json(json!({ "ok": crate::covers::start_refetch(st) })).into_response()
}

async fn api_pick_folder(State(st): State<AppState>) -> Response {
    {
        let mut p = st.pick.lock().unwrap();
        if p.running {
            return json_response(StatusCode::CONFLICT, json!({ "ok": false }));
        }
        p.running = true;
        p.path.clear();
        p.error.clear();
    }
    let Some(app) = st.app.read().unwrap().clone() else {
        let mut p = st.pick.lock().unwrap();
        p.running = false;
        p.error = "app not ready".into();
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "app not ready");
    };
    let st2 = st.clone();
    tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let picked = app.dialog().file().blocking_pick_folder();
        let path = picked
            .and_then(|fp| fp.into_path().ok())
            .map(|p| p.to_string_lossy().replace('/', "\\"))
            .unwrap_or_default();
        let mut p = st2.pick.lock().unwrap();
        p.path = path;
        p.running = false;
    });
    Json(json!({ "ok": true })).into_response()
}

async fn api_pick_status(State(st): State<AppState>) -> Response {
    let p = st.pick.lock().unwrap().to_json();
    Json(p).into_response()
}

// ---------------------------------------------------------------- 图片
async fn thumb_handler(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some(raw) = q.get("path").cloned() else {
        return err_json(StatusCode::FORBIDDEN, "not allowed");
    };
    let st2 = st.clone();
    let Some(p) = tauri::async_runtime::spawn_blocking(move || safe_image_path(&st2, &raw))
        .await
        .ok()
        .flatten()
    else {
        return err_json(StatusCode::FORBIDDEN, "not allowed");
    };
    let Ok(meta) = tokio::fs::metadata(&p).await else {
        return err_json(StatusCode::NOT_FOUND, "gone");
    };
    let mtime = crate::util::secs(&meta);
    let bytes = crate::thumbs::thumb_bytes(&st, p.clone(), mtime, meta.len()).await;
    match bytes {
        Ok(b) => bytes_response("image/jpeg", b, true),
        Err(orig) => bytes_response(mime_by_ext(&p), orig, false),
    }
}

async fn image_handler(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some(raw) = q.get("path").cloned() else {
        return err_json(StatusCode::FORBIDDEN, "not allowed");
    };
    let Some(p) = tauri::async_runtime::spawn_blocking(move || safe_image_path(&st, &raw))
        .await
        .ok()
        .flatten()
    else {
        return err_json(StatusCode::FORBIDDEN, "not allowed");
    };
    match tokio::fs::File::open(&p).await {
        Ok(file) => {
            let stream = ReaderStream::new(file);
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, mime_by_ext(&p))
                .header(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=604800, immutable"),
                )
                .body(axum::body::Body::from_stream(stream))
                .unwrap()
        }
        Err(_) => err_json(StatusCode::NOT_FOUND, "read failed"),
    }
}

async fn cover_handler(State(st): State<AppState>, Query(q): Query<HashMap<String, String>>) -> Response {
    let Some(game) = q.get("game").map(|g| percent_decode(g)) else {
        return err_json(StatusCode::NOT_FOUND, "no game");
    };
    if game.is_empty() {
        return err_json(StatusCode::NOT_FOUND, "no game");
    }
    // 1) 手动 cover.*
    let st_m = st.clone();
    let game_m = game.clone();
    if let Ok(Some(p)) = tauri::async_runtime::spawn_blocking(move || crate::thumbs::cover_manual(&st_m, &game_m)).await {
        if let Ok(b) = tokio::fs::read(&p).await {
            return bytes_response(mime_by_ext(&p), b, true);
        }
    }
    // 2) 已缓存封面
    let cached = st.covers_dir().join(format!("{}.jpg", crate::covers::cover_hash(&game)));
    if cached.is_file() {
        if let Ok(b) = tokio::fs::read(&cached).await {
            return bytes_response("image/jpeg", b, true);
        }
    }
    // 3) 兜底：最新截图裁 2:3
    let st2 = st.clone();
    let game2 = game.clone();
    let generated = tauri::async_runtime::spawn_blocking(move || crate::covers::generate_fallback(&st2, &game2))
        .await
        .ok()
        .flatten();
    match generated {
        Some(p) if p.is_file() => match tokio::fs::read(&p).await {
            Ok(b) => bytes_response("image/jpeg", b, true),
            Err(_) => err_json(StatusCode::NOT_FOUND, "no shots"),
        },
        _ => err_json(StatusCode::NOT_FOUND, "no shots"),
    }
}


// ---------------------------------------------------------------- 图库统计与缓存管理
fn dir_size_recursive(p: &Path) -> u64 {
    if !p.is_dir() {
        return 0;
    }
    walkdir::WalkDir::new(p)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok().map(|m| m.len()))
        .sum()
}

async fn api_stats(State(st): State<AppState>) -> Response {
    let (games_count, shots_count, cache_bytes) = tauri::async_runtime::spawn_blocking(move || {
        let (games_count, shots_count) = {
            let conn = st.lock_db();
            crate::db::counts(&conn)
        };
        let cache_bytes =
            dir_size_recursive(&st.thumbs_dir()) + dir_size_recursive(&st.covers_dir());
        (games_count, shots_count, cache_bytes)
    })
    .await
    .unwrap_or((0, 0, 0));
    Json(json!({
        "games_count": games_count,
        "shots_count": shots_count,
        "cache_bytes": cache_bytes,
    }))
    .into_response()
}

fn thumb_key_of(path: &str, mtime: f64, size: i64) -> String {
    // 与 thumbs::thumb_bytes 保持一致：/thumb 请求传入的是 canonicalize 后的路径，
    // 而数据库里存的是 walkdir 普通路径，直接用库内路径算键会把有效缩略图误判为孤立文件。
    let canon = Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path));
    crate::thumbs::cache_key(&canon, mtime, size.max(0) as u64)
}

async fn api_cache_clean(State(st): State<AppState>) -> Response {
    let (removed_shots, freed) = tauri::async_runtime::spawn_blocking(move || {
        // 1) 原图已缺失的失效记录
        let rows = {
            let conn = st.lock_db();
            crate::db::all_paths_with_meta(&conn)
        };
        let mut missing: Vec<String> = Vec::new();
        let mut valid: HashSet<String> = HashSet::new();
        for (path, _game, mtime, size, _fav) in &rows {
            if Path::new(path).exists() {
                valid.insert(thumb_key_of(path, mtime.unwrap_or(0.0), *size));
            } else {
                missing.push(path.clone());
            }
        }
        let removed_shots = missing.len() as u64;
        if !missing.is_empty() {
            let conn = st.lock_db();
            crate::db::delete_paths(&conn, &missing);
        }
        // 2) 孤立缩略图（不再被任何现存截图引用的缓存文件）
        let mut freed: u64 = 0;
        if let Ok(entries) = std::fs::read_dir(st.thumbs_dir()) {
            for e in entries.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !valid.contains(&stem) {
                    freed += e.metadata().map(|m| m.len()).unwrap_or(0);
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        (removed_shots, freed)
    })
    .await
    .unwrap_or((0, 0));
    Json(json!({ "ok": true, "removed_shots": removed_shots, "freed_bytes": freed })).into_response()
}

async fn api_cache_clear(State(st): State<AppState>) -> Response {
    let freed = tauri::async_runtime::spawn_blocking(move || {
        let mut freed: u64 = 0;
        // 缩略图缓存：全部清空（按需自动重建）
        if let Ok(entries) = std::fs::read_dir(st.thumbs_dir()) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() {
                    freed += e.metadata().map(|m| m.len()).unwrap_or(0);
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
        // 封面缓存：保留「手动指定」的缓存封面（散图归属），其余自动生成/联网抓取的清掉
        let meta = crate::covers::load_meta(&st);
        if let Ok(entries) = std::fs::read_dir(st.covers_dir()) {
            for e in entries.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let name = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                if name == "meta.json" {
                    continue;
                }
                let stem = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let is_manual = meta
                    .get(&stem)
                    .and_then(|v| v.get("source"))
                    .and_then(|s| s.as_str())
                    == Some("manual");
                if is_manual {
                    continue;
                }
                freed += e.metadata().map(|m| m.len()).unwrap_or(0);
                let _ = std::fs::remove_file(&p);
            }
        }
        // 只保留手动封面记录；同时清掉「无匹配」负缓存，下次抓取会重新尝试
        crate::covers::update_meta(&st, |m| {
            m.retain(|_, v| {
                v.get("source").and_then(|s| s.as_str()) == Some("manual")
            });
        });
        freed
    })
    .await
    .unwrap_or(0);
    Json(json!({ "ok": true, "freed_bytes": freed })).into_response()
}

async fn fallback_404() -> Response {
    err_json(StatusCode::NOT_FOUND, "not found")
}

// ---------------------------------------------------------------- 游戏管理（右键菜单）
#[derive(serde::Deserialize)]
struct NameBody {
    name: String,
}

/// 定位游戏目录：优先任意截图的父目录（兼容嵌套），否则按约定目录
fn find_game_dir(state: &AppState, game: &str) -> Option<PathBuf> {
    let parent = {
        let conn = state.lock_db();
        conn.query_row(
            "SELECT path FROM shots WHERE game = ?1 LIMIT 1",
            [game],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .and_then(|p| Path::new(&p).parent().map(|x| x.to_path_buf()))
    };
    parent.or_else(|| {
        crate::thumbs::game_loc_for(state, game).map(|loc| match loc {
            GameLoc::Subfolder(d) | GameLoc::Scatter(d) => d,
        })
    })
}

async fn api_open_folder(State(st): State<AppState>, Json(b): Json<NameBody>) -> Response {
    let dir = tauri::async_runtime::spawn_blocking(move || find_game_dir(&st, &b.name))
        .await
        .ok()
        .flatten();
    let Some(dir) = dir else {
        return err_json(StatusCode::NOT_FOUND, "找不到游戏目录");
    };
    match std::process::Command::new("explorer")
        .arg(crate::util::strip_unc_prefix(&dir))
        .spawn()
    {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn api_cover_upload(
    State(st): State<AppState>,
    mut multipart: axum::extract::Multipart,
) -> Response {
    // multipart/form-data：字段 name（游戏名）+ file（图片二进制）
    let mut name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        match field.name().unwrap_or("") {
            "name" => {
                if let Ok(s) = field.text().await {
                    name = Some(s);
                }
            }
            "file" => {
                if let Ok(b) = field.bytes().await {
                    file_bytes = Some(b.to_vec());
                }
            }
            _ => {}
        }
    }
    let Some(name) = name.filter(|s| !s.is_empty()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing name");
    };
    let Some(body) = file_bytes else {
        return err_json(StatusCode::BAD_REQUEST, "missing file");
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(img) = image::load_from_memory(&body) else {
            return err_json(StatusCode::BAD_REQUEST, "不是有效图片文件（支持 jpg/png/webp）");
        };
        let rgb = img.to_rgb8();
        let mut buf = Cursor::new(Vec::new());
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 90);
        if rgb.write_with_encoder(enc).is_err() {
            return err_json(StatusCode::INTERNAL_SERVER_ERROR, "封面编码失败");
        }
        let cover_t;
        match crate::thumbs::game_loc_for(&st, &name) {
            Some(GameLoc::Subfolder(dir)) => {
                let target = dir.join("cover.jpg");
                if std::fs::write(&target, buf.into_inner()).is_err() {
                    return err_json(StatusCode::INTERNAL_SERVER_ERROR, "写入 cover.jpg 失败");
                }
                // 手动封面不应作为截图出现在画廊里：立即移除已索引的记录与缩略图
                let target_str = target.to_string_lossy().to_string();
                let file_meta = std::fs::metadata(&target).ok();
                let mtime = file_meta.as_ref().map(crate::util::secs).unwrap_or(0.0);
                let size = file_meta.as_ref().map(|m| m.len()).unwrap_or(0) as i64;
                let thumb_key = thumb_key_of(&target_str, mtime, size);
                {
                    let conn = st.lock_db();
                    crate::db::delete_paths(&conn, &[target_str]);
                }
                let _ = std::fs::remove_file(st.thumbs_dir().join(format!("{thumb_key}.jpg")));
                cover_t = mtime;
            }
            Some(GameLoc::Scatter(_)) => {
                // 散图归属：根目录不写文件，封面写进缓存目录并标记 manual
                std::fs::create_dir_all(st.covers_dir()).ok();
                let h = crate::covers::cover_hash(&name);
                let target = st.covers_dir().join(format!("{h}.jpg"));
                if std::fs::write(&target, buf.into_inner()).is_err() {
                    return err_json(StatusCode::INTERNAL_SERVER_ERROR, "封面写入失败");
                }
                cover_t = std::fs::metadata(&target)
                    .map(|m| crate::util::secs(&m))
                    .unwrap_or(0.0);
                crate::covers::update_meta(&st, |meta| {
                    meta.insert(h, json!({ "game": name, "source": "manual" }));
                });
            }
            None => return err_json(StatusCode::NOT_FOUND, "找不到游戏目录"),
        }
        Json(json!({ "ok": true, "cover_t": cover_t })).into_response()
    })
    .await
    .unwrap_or_else(|_| err_json(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))
}

/// 清除封面：删掉游戏目录里的手动 cover.*（这些是最高优先级，不清掉会一直盖住新封面）
/// 以及缓存目录里按显示名存的封面文件与元数据记录；之后重新扫描/同步封面即可重新获取。
async fn api_clear_cover(State(st): State<AppState>, Json(b): Json<NameBody>) -> Response {
    let removed = tauri::async_runtime::spawn_blocking(move || {
        let game = b.name;
        let mut removed: Vec<String> = Vec::new();

        if let Some(GameLoc::Subfolder(dir) | GameLoc::Scatter(dir)) =
            crate::thumbs::game_loc_for(&st, &game)
        {
            for ext in ["jpg", "jpeg", "png", "webp", "bmp"] {
                let p = dir.join(format!("cover.{ext}"));
                if !p.is_file() {
                    continue;
                }
                // 手动封面若曾被扫进截图库，同步移除索引与缩略图
                let meta = std::fs::metadata(&p).ok();
                let mtime = meta.as_ref().map(crate::util::secs).unwrap_or(0.0);
                let size = meta.as_ref().map(|m| m.len()).unwrap_or(0) as i64;
                let ps = p.to_string_lossy().to_string();
                let thumb_key = thumb_key_of(&ps, mtime, size);
                {
                    let conn = st.lock_db();
                    crate::db::delete_paths(&conn, &[ps.clone()]);
                }
                let _ = std::fs::remove_file(st.thumbs_dir().join(format!("{thumb_key}.jpg")));
                if std::fs::remove_file(&p).is_ok() {
                    removed.push(ps);
                }
            }
        }

        let h = crate::covers::cover_hash(&game);
        let cached = st.covers_dir().join(format!("{h}.jpg"));
        if cached.is_file() && std::fs::remove_file(&cached).is_ok() {
            removed.push(cached.to_string_lossy().to_string());
        }
        crate::covers::update_meta(&st, |meta| {
            meta.remove(&h);
        });
        removed
    })
    .await
    .unwrap_or_default();

    Json(json!({ "ok": true, "removed": removed })).into_response()
}

/// 重命名只改画廊显示名：本地文件夹保持不动，后续截图照常落到原文件夹；
/// 通过 config.game_aliases 持久化目录→显示名，扫描与封面同步都以显示名为准。
async fn api_rename(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let Some(old) = b.get("old_name").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing old_name");
    };
    let Some(new_name) = b.get("new_name").and_then(|v| v.as_str()).map(|s| s.trim().to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing new_name");
    };
    if new_name.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "新名称不能为空");
    }
    if new_name == old {
        return Json(json!({ "ok": true })).into_response();
    }
    tauri::async_runtime::spawn_blocking(move || {
        {
            let conn = st.lock_db();
            if crate::db::game_exists(&conn, &new_name) {
                return err_json(StatusCode::CONFLICT, "已存在同名游戏");
            }
        }
        let Some(loc) = crate::thumbs::game_loc_for(&st, &old) else {
            return err_json(StatusCode::NOT_FOUND, "找不到游戏目录");
        };
        let dir = match loc {
            GameLoc::Subfolder(d) | GameLoc::Scatter(d) => d,
        };
        let folder_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        {
            let conn = st.lock_db();
            crate::db::rename_game_display(&conn, &old, &new_name);
        }

        // 显示名映射：改回文件夹原名时删除别名；先按路径规范化清掉同目录旧键
        let key = dir.to_string_lossy().to_string();
        let norm = crate::util::norm_lower(&dir);
        let same_as_folder = new_name.to_lowercase() == folder_name.to_lowercase();
        st.update_config(|cfg| {
            cfg.game_aliases
                .retain(|k, _| crate::util::norm_lower(Path::new(k)) != norm);
            if !same_as_folder {
                cfg.game_aliases.insert(key, new_name.clone());
            }
            for p in &mut cfg.pinned_games {
                if p == &old {
                    *p = new_name.clone();
                }
            }
        });

        // 封面缓存跟着显示名走；旧的「无匹配」记录不搬，改名后按新名字重新查询
        let ho = crate::covers::cover_hash(&old);
        let hn = crate::covers::cover_hash(&new_name);
        let old_meta = {
            let meta = crate::covers::load_meta(&st);
            meta.get(&ho).cloned()
        };
        let is_miss = old_meta
            .as_ref()
            .and_then(|v| v.get("source"))
            .and_then(|s| s.as_str())
            == Some("miss");
        let op = st.covers_dir().join(format!("{ho}.jpg"));
        let np = st.covers_dir().join(format!("{hn}.jpg"));
        if op.exists() && !is_miss {
            let _ = std::fs::remove_file(&np);
            let _ = std::fs::rename(&op, &np);
        }
        crate::covers::update_meta(&st, |meta| {
            meta.remove(&hn);
            let entry = meta.remove(&ho);
            if is_miss {
                return;
            }
            if let Some(mut v) = entry {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("game".to_string(), json!(new_name));
                }
                meta.insert(hn, v);
            }
        });
        Json(json!({ "ok": true })).into_response()
    })
    .await
    .unwrap_or_else(|_| err_json(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))
}

async fn api_delete_game(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let Some(name) = b.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing name");
    };
    let delete_files = b.get("delete_files").and_then(|v| v.as_bool()).unwrap_or(false);
    let confirmed = b.get("confirmed").and_then(|v| v.as_bool()).unwrap_or(false);
    // 安全校验：删除本地文件夹必须携带二次确认标记
    if delete_files && !confirmed {
        return err_json(StatusCode::BAD_REQUEST, "缺少二次确认（confirmed）");
    }
    tauri::async_runtime::spawn_blocking(move || {
        let loc = crate::thumbs::game_loc_for(&st, &name);
        let mut note = String::new();

        if delete_files {
            match &loc {
                Some(GameLoc::Subfolder(dir)) => {
                    if crate::util::send_to_recycle_bin(dir).is_err() {
                        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "移入回收站失败（文件夹保留）");
                    }
                }
                Some(GameLoc::Scatter(_)) => {
                    // 散图归属：根目录是用户配置的目录，绝不整目录删除
                    note = "该游戏来自根目录散图，已仅移除索引（未删除根目录）".into();
                }
                None => note = "未找到本地文件夹，仅移除索引".into(),
            }
        } else {
            // 仅移除：加入忽略名单，防止重新扫描再次扫入
            st.update_config(|cfg| {
                if !cfg.ignored_games.iter().any(|g| g == &name) {
                    cfg.ignored_games.push(name.clone());
                }
            });
            note = "已加入忽略名单，重新扫描不会再扫入".into();
        }

        // 数据库与封面缓存清理；同时移除显示名映射，避免同名残影
        {
            let conn = st.lock_db();
            crate::db::delete_game(&conn, &name);
        }
        // 文件夹已删除才清映射；仅移出画廊时保留，扫描靠它匹配忽略名单
        st.update_config(|cfg| {
            cfg.pinned_games.retain(|g| g != &name);
            if delete_files {
                if let Some(GameLoc::Subfolder(d)) = &loc {
                    let norm = crate::util::norm_lower(d);
                    cfg.game_aliases
                        .retain(|k, _| crate::util::norm_lower(Path::new(k)) != norm);
                }
            }
        });
        st.bump_revision();
        let h = crate::covers::cover_hash(&name);
        let _ = std::fs::remove_file(st.covers_dir().join(format!("{h}.jpg")));
        crate::covers::update_meta(&st, |meta| {
            meta.remove(&h);
        });

        Json(json!({ "ok": true, "note": note })).into_response()
    })
    .await
    .unwrap_or_else(|_| err_json(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))
}

// ---------------------------------------------------------------- 单张截图快捷操作
async fn api_shot_open_folder(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let Some(raw) = b.get("path").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing path");
    };
    let Some(p) = tauri::async_runtime::spawn_blocking(move || safe_image_path(&st, &raw))
        .await
        .ok()
        .flatten()
    else {
        return err_json(StatusCode::FORBIDDEN, "not allowed");
    };
    let display = crate::util::strip_unc_prefix(&p);
    match std::process::Command::new("explorer")
        .arg("/select,")
        .arg(&display)
        .spawn()
    {
        Ok(_) => Json(json!({ "ok": true })).into_response(),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn api_shot_delete(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let Some(raw) = b.get("path").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing path");
    };
    let delete_file = b.get("delete_file").and_then(|v| v.as_bool()).unwrap_or(true);
    let confirmed = b.get("confirmed").and_then(|v| v.as_bool()).unwrap_or(false);
    if delete_file && !confirmed {
        return err_json(StatusCode::BAD_REQUEST, "缺少二次确认（confirmed）");
    }
    tauri::async_runtime::spawn_blocking(move || {
        let Some(p) = safe_image_path(&st, &raw) else {
            return err_json(StatusCode::FORBIDDEN, "not allowed");
        };
        // 先算缩略图键，再移入回收站（键依赖 mtime/size）
        let meta = std::fs::metadata(&p).ok();
        let mtime = meta.as_ref().map(crate::util::secs).unwrap_or(0.0);
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0) as i64;
        let key = thumb_key_of(&p.to_string_lossy(), mtime, size);

        if delete_file {
            if let Err(e) = crate::util::send_to_recycle_bin(&p) {
                return err_json(StatusCode::INTERNAL_SERVER_ERROR, &format!("移入回收站失败：{e}"));
            }
        }
        let _ = std::fs::remove_file(st.thumbs_dir().join(format!("{key}.jpg")));
        let game_of_path: Option<String> = {
            let conn = st.lock_db();
            let game = conn
                .query_row("SELECT game FROM shots WHERE path = ?1", [&raw], |r| r.get(0))
                .ok();
            crate::db::delete_paths(&conn, &[raw]);
            game
        };
        // 兜底封面来自最新截图；删掉被引用的截图后让缓存失效，下次按新图重新生成
        if let Some(game) = game_of_path {
            let h = crate::covers::cover_hash(&game);
            let cover_meta = crate::covers::load_meta(&st);
            let is_fallback = cover_meta
                .get(&h)
                .and_then(|v| v.get("source"))
                .and_then(|s| s.as_str())
                == Some("fallback");
            if is_fallback {
                let _ = std::fs::remove_file(st.covers_dir().join(format!("{h}.jpg")));
            }
        }
        Json(json!({ "ok": true })).into_response()
    })
    .await
    .unwrap_or_else(|_| err_json(StatusCode::INTERNAL_SERVER_ERROR, "internal error"))
}

// ---------------------------------------------------------------- 应用退出确认
async fn api_app_close(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let action = b.get("action").and_then(|v| v.as_str()).unwrap_or("cancel");
    let Some(app) = st.app.read().unwrap_or_else(|e| e.into_inner()).clone() else {
        return err_json(StatusCode::INTERNAL_SERVER_ERROR, "app not ready");
    };
    match action {
        "quit" => {
            // 记住选择：下次关闭窗口直接退出，不再弹确认框
            st.update_config(|cfg| {
                cfg.close_action = "quit".to_string();
                cfg.tray_on_close = false;
            });
            app.exit(0);
            Json(json!({ "ok": true })).into_response()
        }
        "tray" => {
            // 记住选择：下次关闭窗口直接收进托盘，不再弹确认框
            st.update_config(|cfg| {
                cfg.close_action = "tray".to_string();
                cfg.tray_on_close = true;
            });
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.hide();
            }
            Json(json!({ "ok": true })).into_response()
        }
        "cancel" => Json(json!({ "ok": true })).into_response(),
        _ => err_json(StatusCode::BAD_REQUEST, "unknown action"),
    }
}

async fn api_open_url(Json(b): Json<serde_json::Value>) -> Response {
    let Some(raw) = b.get("url").and_then(|v| v.as_str()).map(|s| s.trim()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing url");
    };
    let Ok(parsed) = raw.parse::<tauri::Url>() else {
        return err_json(StatusCode::BAD_REQUEST, "invalid url");
    };
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return err_json(StatusCode::BAD_REQUEST, "only https urls allowed");
    }
    let url = parsed.to_string();
    match tauri::async_runtime::spawn_blocking(move || crate::util::open_external_url(&url)).await {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn api_game_pin(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let Some(name) = b.get("name").and_then(|v| v.as_str()).map(|s| s.trim().to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing name");
    };
    if name.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "missing name");
    }
    let pinned = b.get("pinned").and_then(|v| v.as_bool()).unwrap_or(true);
    st.update_config(|cfg| {
        cfg.pinned_games.retain(|g| g != &name);
        if pinned {
            cfg.pinned_games.insert(0, name.clone());
        }
    });
    st.bump_revision();
    Json(json!({ "ok": true, "pinned": pinned })).into_response()
}

async fn api_game_restore(State(st): State<AppState>, Json(b): Json<NameBody>) -> Response {
    let name = b.name.trim().to_string();
    if name.is_empty() {
        return err_json(StatusCode::BAD_REQUEST, "missing name");
    }
    let mut removed = false;
    st.update_config(|cfg| {
        let before = cfg.ignored_games.len();
        cfg.ignored_games.retain(|g| g != &name);
        removed = cfg.ignored_games.len() != before;
    });
    if removed {
        st.bump_revision();
        crate::scan::start(st.clone());
    }
    Json(json!({ "ok": true, "removed": removed })).into_response()
}

async fn api_shot_copy(State(st): State<AppState>, Json(b): Json<serde_json::Value>) -> Response {
    let Some(raw) = b.get("path").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
        return err_json(StatusCode::BAD_REQUEST, "missing path");
    };
    match tauri::async_runtime::spawn_blocking(move || {
        let Some(p) = safe_image_path(&st, &raw) else {
            return Err((StatusCode::FORBIDDEN, "not allowed".to_string()));
        };
        crate::util::copy_image_to_clipboard(&p)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))
    })
    .await
    {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err((code, msg))) => err_json(code, &msg),
        Err(e) => err_json(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

// ---------------------------------------------------------------- 路由装配
pub async fn serve(
    _app: tauri::AppHandle,
    state: AppState,
    port_tx: std::sync::mpsc::Sender<u16>,
) {
    let preferred_port: u16 = std::env::var("GSG_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8787);

    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", preferred_port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[!] {preferred_port} 端口占用（{e}），自动切换随机空闲端口");
            match tokio::net::TcpListener::bind("127.0.0.1:0").await {
                Ok(l) => l,
                Err(e2) => {
                    eprintln!("[!] 绑定本地端口失败: {e2}");
                    return;
                }
            }
        }
    };

    let port = listener.local_addr().map(|a| a.port()).unwrap_or(preferred_port);
    let _ = port_tx.send(port);

    let guard = GuardCtx {
        port,
        token: state.token.clone(),
    };

    let router: Router = Router::new()
        .route("/api/games", axum::routing::get(api_games))
        .route("/api/games/{name}/shots", axum::routing::get(api_shots))
        .route("/api/favorites", axum::routing::get(api_favorites))
        .route("/api/on-this-day", axum::routing::get(api_on_this_day))
        .route(
            "/api/settings",
            axum::routing::get(api_get_settings).post(api_save_settings),
        )
        .route("/api/scan", axum::routing::post(api_scan))
        .route("/api/scan/status", axum::routing::get(api_scan_status))
        .route("/api/covers/status", axum::routing::get(api_cover_status))
        .route("/api/covers/refetch", axum::routing::post(api_covers_refetch))
        .route("/api/stats", axum::routing::get(api_stats))
        .route("/api/cache/clean", axum::routing::post(api_cache_clean))
        .route("/api/cache/clear", axum::routing::post(api_cache_clear))
        .route("/api/pick-folder", axum::routing::post(api_pick_folder))
        .route("/api/pick-folder/status", axum::routing::get(api_pick_status))
        .route("/api/fav", axum::routing::post(api_fav))
        .route("/api/games/open-folder", axum::routing::post(api_open_folder))
        .route("/api/games/cover", axum::routing::post(api_cover_upload))
        .route("/api/games/cover/clear", axum::routing::post(api_clear_cover))
        .route("/api/games/rename", axum::routing::post(api_rename))
        .route("/api/games/pin", axum::routing::post(api_game_pin))
        .route("/api/games/restore", axum::routing::post(api_game_restore))
        .route("/api/games/delete", axum::routing::post(api_delete_game))
        .route("/api/app/close", axum::routing::post(api_app_close))
        .route("/api/open-url", axum::routing::post(api_open_url))
        .route("/api/shots/open-folder", axum::routing::post(api_shot_open_folder))
        .route("/api/shots/copy", axum::routing::post(api_shot_copy))
        .route("/api/shots/delete", axum::routing::post(api_shot_delete))
        .route("/thumb", axum::routing::get(thumb_handler))
        .route("/image", axum::routing::get(image_handler))
        .route("/cover", axum::routing::get(cover_handler))
        .route("/", axum::routing::get(index_handler))
        .route("/index.html", axum::routing::get(index_handler))
        .route("/app.js", axum::routing::get(appjs_handler))
        .route("/dotfield.js", axum::routing::get(dotfieldjs_handler))
        .route("/style.css", axum::routing::get(style_handler))
        .route("/favicon.svg", axum::routing::get(favicon_handler))
        .fallback(fallback_404)
        .layer(axum::middleware::from_fn_with_state(guard, guard_layer))
        .layer(axum::middleware::from_fn(cache_layer))
        .with_state(state);

    eprintln!("[√] HTTP 服务已启动: http://127.0.0.1:{port}");
    let _ = axum::serve(listener, router).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    #[test]
    fn guard_blocks_rebinding_csrf_and_unauth() {
        let ctx = GuardCtx {
            port: 8787,
            token: "secret123".into(),
        };

        let mut bad_host = HeaderMap::new();
        bad_host.insert(header::HOST, "evil.com:8787".parse().unwrap());
        assert_eq!(check_guard(&ctx, &bad_host, "/"), Err("forbidden host"));

        let mut bad_origin = HeaderMap::new();
        bad_origin.insert(header::HOST, "127.0.0.1:8787".parse().unwrap());
        bad_origin.insert(header::ORIGIN, "https://evil.com".parse().unwrap());
        assert_eq!(check_guard(&ctx, &bad_origin, "/api/games"), Err("forbidden origin"));

        let mut bad_sfs = HeaderMap::new();
        bad_sfs.insert(header::HOST, "127.0.0.1:8787".parse().unwrap());
        bad_sfs.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert_eq!(check_guard(&ctx, &bad_sfs, "/"), Err("forbidden fetch site"));
        assert_eq!(check_guard(&ctx, &bad_sfs, "/api/games"), Err("forbidden fetch site"));

        let mut top_nav = bad_sfs.clone();
        top_nav.insert("sec-fetch-mode", "navigate".parse().unwrap());
        top_nav.insert("sec-fetch-dest", "document".parse().unwrap());
        assert!(check_guard(&ctx, &top_nav, "/").is_ok());

        let mut unauth = HeaderMap::new();
        unauth.insert(header::HOST, "127.0.0.1:8787".parse().unwrap());
        assert_eq!(check_guard(&ctx, &unauth, "/api/shots/delete"), Err("unauthorized"));
        assert_eq!(check_guard(&ctx, &unauth, "/image"), Err("unauthorized"));
        assert!(check_guard(&ctx, &unauth, "/").is_ok());

        let mut ok_hdr = unauth.clone();
        ok_hdr.insert("x-gsg-token", "secret123".parse().unwrap());
        assert!(check_guard(&ctx, &ok_hdr, "/api/shots/delete").is_ok());

        let mut ok_cookie = unauth;
        ok_cookie.insert(header::COOKIE, "other=1; gsg_token=secret123".parse().unwrap());
        assert!(check_guard(&ctx, &ok_cookie, "/image").is_ok());
    }
}
