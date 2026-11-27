//! 增量扫描：根目录 → 游戏 → 截图索引（语义对齐 server.py 的 scan_worker）
use crate::state::AppState;
use crate::{db, util};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const IMAGE_EXTS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "bmp"];
/// 游戏目录根部的手动封面，不算截图
const COVER_NAMES: [&str; 5] = ["cover.jpg", "cover.jpeg", "cover.png", "cover.webp", "cover.bmp"];

fn is_cover_name(name: &str) -> bool {
    let n = name.to_lowercase();
    COVER_NAMES.contains(&n.as_str())
}

pub fn start(state: AppState) -> bool {
    {
        let mut s = state.scan.lock().unwrap();
        if s.running {
            return false;
        }
        s.running = true;
        s.done = 0;
        s.total = 0;
        s.current.clear();
    }
    std::thread::spawn(move || worker(state));
    true
}

fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTS.contains(&e.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// 读取 (宽, 高, 拍摄时间)；时间优先 EXIF，回退 mtime
fn read_meta(p: &Path, mtime: f64) -> (Option<i64>, Option<i64>, Option<String>) {
    let fallback = util::fmt_local_time(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs_f64(mtime));

    // 尺寸：只读头，快
    let dims = image::image_dimensions(p).ok();

    // EXIF 拍摄时间
    let mut taken = None;
    if let Ok(file) = std::fs::File::open(p) {
        let mut buf = std::io::BufReader::new(file);
        if let Ok(exif) = exif::Reader::new().read_from_container(&mut buf) {
            let field = exif
                .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
                .or_else(|| exif.get_field(exif::Tag::DateTime, exif::In::PRIMARY));
            if let Some(f) = field {
                if let exif::Value::Ascii(v) = &f.value {
                    if let Some(first) = v.first() {
                        let raw = String::from_utf8_lossy(first).trim().to_string();
                        // "2026:11:07 02:49:00" → "2026-11-07 02:49:00"
                        let mut s = raw.replacen(":", "-", 2).replacen(":", "-", 1);
                        if s.len() >= 19 {
                            s = s[..19].to_string();
                        }
                        if s.len() == 19 {
                            taken = Some(s);
                        }
                    }
                }
            }
        }
    }
    (dims.map(|d| d.0 as i64), dims.map(|d| d.1 as i64), taken.or(fallback))
}

fn worker(state: AppState) {
    let roots = state.config.read().unwrap().roots.clone();
    let ignored: std::collections::HashSet<String> =
        state.config.read().unwrap().ignored_games.iter().cloned().collect();
    // 显示名映射：重命名只改显示名，扫描时要按目录还原，否则会退回文件夹名
    let aliases: HashMap<String, String> = state
        .config
        .read()
        .unwrap()
        .game_aliases
        .iter()
        .map(|(k, v)| (util::norm_lower(Path::new(k)), v.clone()))
        .collect();
    let display_of = |dir: &Path, fallback: &str| -> String {
        aliases
            .get(&util::norm_lower(dir))
            .cloned()
            .unwrap_or_else(|| fallback.to_string())
    };

    // 收集 (路径, 游戏)
    let mut found: Vec<(String, String)> = Vec::new();
    // 各游戏目录根部的手动封面路径（规范化小写），扫描与清理都要跳过
    let mut manual_covers: HashSet<String> = HashSet::new();
    for root in &roots {
        let rootp = Path::new(root);
        if !rootp.is_dir() {
            continue;
        }
        let root_game = rootp
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "未分类".into());
        let root_display = display_of(rootp, &root_game);
        for ext in ["jpg", "jpeg", "png", "webp", "bmp"] {
            manual_covers.insert(util::norm_lower(&rootp.join(format!("cover.{ext}"))));
        }
        let mut children: Vec<std::path::PathBuf> = match std::fs::read_dir(rootp) {
            Ok(it) => it.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
            Err(_) => continue,
        };
        children.sort();
        for child in children {
            let cname = file_name(&child);
            if cname.starts_with('.') || cname.starts_with('$') {
                continue;
            }
            if child.is_dir() {
                let display = display_of(&child, &cname);
                if ignored.contains(&display) || ignored.contains(&cname) {
                    continue; // 已被「仅从画廊移除」的游戏：扫描跳过
                }
                for ext in ["jpg", "jpeg", "png", "webp", "bmp"] {
                    manual_covers.insert(util::norm_lower(&child.join(format!("cover.{ext}"))));
                }
                for entry in walkdir::WalkDir::new(&child).follow_links(false) {
                    let Ok(entry) = entry else { continue };
                    let p = entry.path();
                    if !p.is_file() || !is_image(p) {
                        continue;
                    }
                    let name = file_name(p);
                    if name.starts_with('.') {
                        continue;
                    }
                    if is_cover_name(&name) && manual_covers.contains(&util::norm_lower(p)) {
                        continue; // 手动封面，不进截图库
                    }
                    found.push((p.to_string_lossy().to_string(), display.clone()));
                }
            } else if child.is_file() && is_image(&child) && !cname.starts_with('.') {
                if ignored.contains(&root_display) || ignored.contains(&root_game) {
                    continue;
                }
                if is_cover_name(&cname) && manual_covers.contains(&util::norm_lower(&child)) {
                    continue; // 根目录散图模式下的手动封面
                }
                found.push((child.to_string_lossy().to_string(), root_display.clone()));
            }
        }
    }

    {
        let mut s = state.scan.lock().unwrap();
        s.total = found.len() as u32;
        s.done = 0;
    }

    // 已知记录 (mtime, size, fav)
    let known: HashMap<String, (f64, i64, i64)> = {
        let conn = state.lock_db();
        db::all_paths_with_meta(&conn)
            .into_iter()
            .map(|(p, _g, m, s, f)| (p, (m.unwrap_or(0.0), s, f)))
            .collect()
    };

    let mut rows: Vec<(String, String, f64, i64, Option<i64>, Option<i64>, Option<String>, i64)> =
        Vec::new();
    for (i, (path, game)) in found.iter().enumerate() {
        let Ok(meta) = std::fs::metadata(path) else { continue };
        let mtime = util::secs(&meta);
        let size = meta.len() as i64;
        let unchanged = known
            .get(path)
            .map(|(m, s, _)| (m - mtime).abs() < 1.0 && *s == size)
            .unwrap_or(false);
        if !unchanged {
            let fav = known.get(path).map(|(_, _, f)| *f).unwrap_or(0);
            let (w, h, taken) = read_meta(Path::new(path), mtime);
            rows.push((path.clone(), game.clone(), mtime, size, w, h, taken, fav));
        }
        if (i + 1) % 20 == 0 || i + 1 == found.len() {
            let mut s = state.scan.lock().unwrap();
            s.done = (i + 1) as u32;
            s.current = Path::new(path)
                .parent()
                .map(|p| file_name(p))
                .unwrap_or_default();
        }
    }

    // 写库
    let changed = !rows.is_empty();
    {
        let conn = state.lock_db();
        db::apply_scan(&conn, &rows);
    }

    // 清理：不在任何现存根目录下 / 文件已删除
    let root_lowers: Vec<String> = roots
        .iter()
        .filter(|r| Path::new(r).exists())
        .filter_map(|r| Path::new(r).canonicalize().ok())
        .map(|pb| util::norm_lower(&pb))
        .map(|s| format!("{s}\\"))
        .collect();
    let mut stale: Vec<String> = Vec::new();
    {
        let conn = state.lock_db();
        for (path, game, _, _, _) in db::all_paths_with_meta(&conn) {
            let pl = path.to_lowercase();
            let under_root = root_lowers.iter().any(|rl| pl.starts_with(rl.as_str()));
            let is_cover = manual_covers.contains(&util::norm_lower(Path::new(&path)));
            if !under_root || !Path::new(&path).exists() || ignored.contains(&game) || is_cover {
                stale.push(path);
            }
        }
    }
    let removed = !stale.is_empty();
    {
        let conn = state.lock_db();
        db::delete_paths(&conn, &stale);
    }

    if changed || removed {
        state.bump_revision();
    }

    let mut s = state.scan.lock().unwrap();
    s.running = false;
    s.current.clear();
}
