//! 三级封面策略：游戏文件夹 cover.* > SteamGridDB 600x900 > 最新截图居中裁 2:3
use crate::state::AppState;
use crate::thumbs::apply_orientation;
use crate::util::md5_hex;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 同时在途的封面抓取任务数；每款游戏内部还有 2 次 API + 1 次图片请求
const COVER_CONCURRENCY: usize = 8;
/// SteamGridDB 明确无匹配的结果缓存 7 天，避免每次全量重查
const MISS_TTL_SECS: i64 = 7 * 24 * 3600;
/// 连续网络错误达到阈值就中止本轮（代理没开时不再把全库硬跑一遍）
const CIRCUIT_BREAK_AFTER: u32 = 8;

/// meta.json 的读-改-写串行锁：抓封面、兜底封面、手动上传都会写它
static META_LOCK: Mutex<()> = Mutex::new(());

pub fn cover_hash(game: &str) -> String {
    md5_hex(game)
}

pub fn load_meta(state: &AppState) -> serde_json::Map<String, serde_json::Value> {
    let p = state.covers_dir().join("meta.json");
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub fn save_meta(state: &AppState, meta: &serde_json::Map<String, serde_json::Value>) {
    let dir = state.covers_dir();
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join("meta.json.tmp");
    // 先写临时文件再原子替换，避免并发读时读到写了一半的 JSON
    let ok = serde_json::to_string_pretty(meta)
        .ok()
        .and_then(|s| std::fs::write(&tmp, s).ok())
        .and_then(|_| std::fs::rename(&tmp, dir.join("meta.json")).ok());
    if ok.is_none() {
        eprintln!("[!] 写入 covers/meta.json 失败");
    }
}

/// meta 读-改-写：串行化整段操作，避免多个写入方互相覆盖
pub fn update_meta<F>(state: &AppState, f: F)
where
    F: FnOnce(&mut serde_json::Map<String, serde_json::Value>),
{
    let _guard = META_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut meta = load_meta(state);
    f(&mut meta);
    save_meta(state, &meta);
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 网络/限流类错误（用于熔断）；本地解码/落盘失败不算
fn is_network_error(e: &str) -> bool {
    e.starts_with("网络错误")
        || e.contains("429")
        || e.contains("SteamGridDB 返回 5")
        || (e.starts_with("海报下载失败") && !e.contains("HTTP "))
}

/// 兜底封面：该游戏最新一张截图居中裁 2:3，缓存为 covers/<hash>.jpg
pub fn generate_fallback(state: &AppState, game: &str) -> Option<PathBuf> {
    let out = state.covers_dir().join(format!("{}.jpg", cover_hash(game)));
    if out.exists() {
        return Some(out);
    }
    let latest = {
        let conn = state.db.lock().unwrap();
        crate::db::latest_shot_of_game(&conn, game)
    }?;
    let ok = (|| -> Result<(), String> {
        let img = image::ImageReader::open(&latest)
            .map_err(|e| e.to_string())?
            .decode()
            .map_err(|e| e.to_string())?;
        let mut img = apply_orientation(PathBuf::from(&latest).as_path(), img).to_rgb8();
        let (w, h) = (img.width() as f64, img.height() as f64);
        let target = 2.0 / 3.0;
        let mut cropped = if w / h > target {
            let nw = (h * target).round() as u32;
            let x = img.width().saturating_sub(nw) / 2;
            let hgt = img.height();
            image::imageops::crop(&mut img, x, 0, nw, hgt).to_image()
        } else {
            let nh = (w / target).round() as u32;
            let y = img.height().saturating_sub(nh) / 2;
            let wdt = img.width();
            image::imageops::crop(&mut img, 0, y, wdt, nh).to_image()
        };
        if cropped.height() > 900 {
            let nw = (cropped.width() as f64 * 900.0 / cropped.height() as f64).round() as u32;
            cropped = image::DynamicImage::ImageRgb8(cropped)
                .resize(nw, 900, image::imageops::FilterType::Lanczos3)
                .to_rgb8();
        }
        std::fs::create_dir_all(state.covers_dir()).ok();
        let tmp = state.covers_dir().join(format!("{}.tmp", cover_hash(game)));
        let mut buf = Cursor::new(Vec::new());
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 88);
        cropped.write_with_encoder(enc).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, buf.into_inner()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if ok.is_err() {
        return None;
    }
    update_meta(state, |meta| {
        meta.insert(
            cover_hash(game),
            serde_json::json!({"game": game, "source": "fallback"}),
        );
    });
    Some(out)
}

/// 简易百分号编码（路径段安全字符集，UTF-8 字节级）
fn urlencoding_lite(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug)]
enum FetchOutcome {
    Found,
    Miss,
    Err(String),
}

/// SGDB GET：网络错误/429 重试一次，避免代理抖动直接算失败
async fn sgdb_get(state: &AppState, url: &str, key: &str) -> Result<reqwest::Response, String> {
    let mut last = String::from("网络错误");
    for attempt in 0..2 {
        match state
            .http
            .get(url)
            .bearer_auth(key)
            .timeout(Duration::from_secs(12))
            .send()
            .await
        {
            Ok(resp) => {
                if resp.status().as_u16() == 429 && attempt == 0 {
                    last = "请求过于频繁（429）".into();
                    tokio::time::sleep(Duration::from_millis(900)).await;
                    continue;
                }
                return Ok(resp);
            }
            Err(e) => {
                last = format!("网络错误: {e}");
                if attempt == 0 {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            }
        }
    }
    Err(last)
}

async fn download_cover(state: &AppState, url: &str) -> Result<Vec<u8>, String> {
    let mut last = String::from("海报下载失败");
    for attempt in 0..2 {
        match state
            .http
            .get(url)
            .timeout(Duration::from_secs(25))
            .send()
            .await
        {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    match resp.bytes().await {
                        Ok(b) => return Ok(b.to_vec()),
                        Err(e) => last = format!("海报下载失败: {e}"),
                    }
                } else {
                    last = format!("海报下载失败: HTTP {}", status.as_u16());
                }
            }
            Err(e) => last = format!("海报下载失败: {e}"),
        }
        if attempt == 0 {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
    Err(last)
}

/// SteamGridDB 搜索：清理搜索词，未命中时用前几个词重试；选竖版海报优先
async fn sgdb_pick(state: &AppState, game: &str, key: &str) -> Result<String, String> {
    let cleaned = game.split_whitespace().collect::<Vec<_>>().join(" ");
    let candidates = [
        cleaned.clone(),
        cleaned
            .split_whitespace()
            .take(3)
            .collect::<Vec<_>>()
            .join(" "),
    ];
    for (attempt, term) in candidates.iter().enumerate() {
        if term.is_empty() {
            continue;
        }
        let url = format!(
            "https://www.steamgriddb.com/api/v2/search/autocomplete/{}",
            urlencoding_lite(term)
        );
        let resp = sgdb_get(state, &url, key).await?;
        let status = resp.status().as_u16();
        if status == 401 {
            return Err("API Key 无效（401），请检查设置里粘贴的 Key".into());
        }
        if status == 403 {
            return Err("API Key 被拒绝（403）".into());
        }
        if status == 429 {
            return Err("请求过于频繁（429），稍后再试".into());
        }
        if status != 200 {
            return Err(format!("SteamGridDB 返回 {status}"));
        }
        let r: serde_json::Value = resp.json().await.map_err(|e| format!("解析失败: {e}"))?;
        let Some(data) = r.get("data").and_then(|v| v.as_array()) else {
            continue;
        };
        if data.is_empty() {
            if attempt + 1 < candidates.len() {
                continue; // 换短词重试
            }
            return Ok(String::new()); // 明确未命中
        }
        let Some(gid) = data[0].get("id").and_then(|v| v.as_i64()) else {
            continue;
        };
        let grids_url = format!(
            "https://www.steamgriddb.com/api/v2/grids/game/{gid}?types=static"
        );
        let resp = sgdb_get(state, &grids_url, key).await?;
        let gstatus = resp.status().as_u16();
        if gstatus != 200 {
            return Err(format!("SteamGridDB 返回 {gstatus}"));
        }
        let g: serde_json::Value = resp.json().await.map_err(|e| format!("解析失败: {e}"))?;
        let grids = g.get("data").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        if grids.is_empty() {
            return Ok(String::new());
        }
        let mut pool: Vec<&serde_json::Value> = grids
            .iter()
            .filter(|x| {
                let h = x.get("height").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let w = x.get("width").and_then(|v| v.as_f64()).unwrap_or(0.0);
                h > w
            })
            .collect();
        if pool.is_empty() {
            pool = grids.iter().collect();
        }
        pool.sort_by(|a, b| {
            let sa = a.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let sb = b.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });
        return Ok(pool
            .first()
            .and_then(|x| x.get("url"))
            .and_then(|u| u.as_str())
            .map(|s| s.to_string())
            .unwrap_or_default());
    }
    Ok(String::new())
}

async fn fetch_one(state: AppState, game: String, key: String) -> (String, FetchOutcome) {
    match sgdb_pick(&state, &game, &key).await {
        Err(e) => (game, FetchOutcome::Err(e)),
        Ok(url) if url.is_empty() => (game, FetchOutcome::Miss),
        Ok(url) => {
            let blob = match download_cover(&state, &url).await {
                Ok(b) => b,
                Err(e) => return (game, FetchOutcome::Err(e)),
            };
            let h = cover_hash(&game);
            let tmp = state.covers_dir().join(format!("{h}.tmp"));
            if std::fs::write(&tmp, &blob).is_err() {
                return (game, FetchOutcome::Err("封面写入失败".into()));
            }
            let ok = image::ImageReader::new(Cursor::new(&blob))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.decode().ok())
                .is_some();
            if !ok {
                let _ = std::fs::remove_file(&tmp);
                return (game, FetchOutcome::Err("下载内容不是有效图片".into()));
            }
            let finalp = state.covers_dir().join(format!("{h}.jpg"));
            if std::fs::rename(&tmp, &finalp).is_err() {
                return (game, FetchOutcome::Err("封面落盘失败".into()));
            }
            (game, FetchOutcome::Found)
        }
    }
}

pub fn start_refetch(state: AppState) -> bool {
    {
        let mut c = state.cover.lock().unwrap();
        if c.running {
            return false;
        }
        c.running = true;
        c.done = 0;
        c.found = 0;
        c.missed = 0;
        c.skipped = 0;
        c.last_error.clear();
        c.current.clear();
    }
    tauri::async_runtime::spawn(async move {
        let games = {
            let conn = state.db.lock().unwrap();
            crate::db::all_games(&conn)
        };
        let key = state.config.read().unwrap().sgdb_key.trim().to_string();
        let meta = load_meta(&state);
        let now = now_unix();

        // 组装待抓取列表：跳过手动封面、已抓到的 sgdb 封面、有效期内的「无匹配」缓存
        let mut todo: Vec<String> = Vec::new();
        let mut manual: Vec<String> = Vec::new();
        let mut skipped = 0u32;
        for game in &games {
            let h = cover_hash(game);
            if crate::thumbs::cover_manual(&state, game).is_some() {
                manual.push(game.clone());
                continue;
            }
            let entry = meta.get(&h);
            let source = entry.and_then(|m| m.get("source")).and_then(|s| s.as_str());
            if source == Some("sgdb")
                && state.covers_dir().join(format!("{h}.jpg")).exists()
            {
                continue; // 已有官方封面，跳过（增量）
            }
            if source == Some("miss") {
                let at = entry
                    .and_then(|m| m.get("at"))
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if now.saturating_sub(at) < MISS_TTL_SECS {
                    skipped += 1;
                    continue; // 近期确认过无匹配，不再反复查
                }
            }
            todo.push(game.clone());
        }
        if !manual.is_empty() {
            update_meta(&state, |m| {
                for game in &manual {
                    m.insert(
                        cover_hash(game),
                        serde_json::json!({ "game": game, "source": "manual" }),
                    );
                }
            });
        }

        {
            let mut c = state.cover.lock().unwrap();
            c.total = todo.len() as u32;
            c.skipped = skipped;
        }

        let mut found = 0u32;
        let mut missed = 0u32;
        let mut last_error = String::new();
        let mut done = 0u32;

        if key.is_empty() {
            last_error = "未配置 API Key".into();
        } else {
            // 覆盖全部任务 + 信号量限流：避免按 4 个一批等待最慢任务造成的尾部空转
            let limiter = Arc::new(tokio::sync::Semaphore::new(COVER_CONCURRENCY));
            let mut set = tokio::task::JoinSet::new();
            for game in &todo {
                let st = state.clone();
                let g = game.clone();
                let k = key.clone();
                let lim = limiter.clone();
                set.spawn(async move {
                    let _permit = lim.acquire_owned().await.ok();
                    fetch_one(st, g, k).await
                });
            }
            let mut consecutive_net_errors = 0u32;
            let mut abort_reason: Option<String> = None;
            while let Some(res) = set.join_next().await {
                let (game, outcome) = match res {
                    Ok(pair) => pair,
                    Err(e) => (String::new(), FetchOutcome::Err(format!("任务失败: {e}"))),
                };
                match outcome {
                    FetchOutcome::Found => {
                        consecutive_net_errors = 0;
                        found += 1;
                        update_meta(&state, |meta| {
                            meta.insert(
                                cover_hash(&game),
                                serde_json::json!({ "game": game, "source": "sgdb" }),
                            );
                        });
                    }
                    FetchOutcome::Miss => {
                        consecutive_net_errors = 0;
                        missed += 1;
                        update_meta(&state, |meta| {
                            meta.insert(
                                cover_hash(&game),
                                serde_json::json!({
                                    "game": game, "source": "miss", "at": now_unix()
                                }),
                            );
                        });
                    }
                    FetchOutcome::Err(e) => {
                        missed += 1;
                        if last_error.is_empty() {
                            last_error = e.clone();
                        }
                        consecutive_net_errors = if is_network_error(&e) {
                            consecutive_net_errors + 1
                        } else {
                            0
                        };
                        // Key 无效会让每个游戏都白跑一遍；网络持续不通同理
                        if e.contains("401") || e.contains("403") {
                            abort_reason = Some(e);
                        } else if consecutive_net_errors >= CIRCUIT_BREAK_AFTER {
                            abort_reason = Some(format!(
                                "连续 {CIRCUIT_BREAK_AFTER} 次网络错误，已中止本轮（{e}）"
                            ));
                        }
                    }
                }
                done += 1;
                {
                    let mut c = state.cover.lock().unwrap();
                    c.done = done;
                    c.current = game;
                    c.found = found;
                    c.missed = missed;
                    c.last_error = last_error.clone();
                }
                if let Some(reason) = abort_reason.take() {
                    set.abort_all();
                    last_error = reason;
                    break;
                }
            }
        }

        let mut c = state.cover.lock().unwrap();
        c.running = false;
        c.current.clear();
        c.done = done;
        c.total = todo.len() as u32;
        c.found = found;
        c.missed = missed;
        c.skipped = skipped;
        c.last_error = last_error;
    });
    true
}
