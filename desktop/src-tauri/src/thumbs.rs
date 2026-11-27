//! 缩略图生成与缓存（640px 长边、LANCZOS3、JPEG q88）+ 原图服务
use crate::state::AppState;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// 读取 EXIF Orientation 并对图像做相应旋转/翻转
pub fn apply_orientation(path: &Path, img: image::DynamicImage) -> image::DynamicImage {
    let orient = std::fs::File::open(path)
        .ok()
        .map(std::io::BufReader::new)
        .and_then(|mut buf| exif::Reader::new().read_from_container(&mut buf).ok())
        .and_then(|exif| exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY).cloned())
        .and_then(|f| match f.value {
            exif::Value::Short(v) => v.first().map(|x| *x),
            _ => None,
        })
        .unwrap_or(1);
    match orient {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => transpose(&img),
        6 => img.rotate90(),
        7 => {
            // transverse = transpose + rotate180
            let t = transpose(&img);
            image::DynamicImage::ImageRgba8(image::imageops::rotate180(&t))
        }
        8 => img.rotate270(),
        _ => img,
    }
}

fn md5_key(p: &Path, mtime: f64, size: u64) -> String {
    crate::util::md5_hex(&format!("{}|{}|{}", p.display(), mtime, size))
}

/// 缩略图缓存键。thumb_bytes 与 /api/cache/clean 必须使用同一算法，
/// 且路径要先 canonicalize（Windows 下会带 \\?\ 前缀）。
pub fn cache_key(p: &Path, mtime: f64, size: u64) -> String {
    md5_key(p, mtime, size)
}

/// 手写转置（image 0.25 的 imageops 没有 transpose）：(x, y) → (y, x)
fn transpose(img: &image::DynamicImage) -> image::DynamicImage {
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let mut out = image::RgbaImage::new(h, w);
    for y in 0..h {
        for x in 0..w {
            out.put_pixel(y, x, *rgba.get_pixel(x, y));
        }
    }
    image::DynamicImage::ImageRgba8(out)
}

fn generate(p: &Path, out: &Path) -> Result<(), String> {
    let img = image::ImageReader::open(p)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let img = apply_orientation(p, img);
    let rgb = img.to_rgb8();
    // 长边 ≤ 640
    let (w, h) = (rgb.width() as f64, rgb.height() as f64);
    let scale = (640.0 / w).min(640.0 / h).min(1.0);
    let rgb = if scale < 1.0 {
        let nw = (w * scale).round() as u32;
        let nh = (h * scale).round() as u32;
        image::DynamicImage::ImageRgb8(rgb).resize(nw, nh, image::imageops::FilterType::Lanczos3).to_rgb8()
    } else {
        rgb
    };
    let mut buf = Cursor::new(Vec::new());
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 88);
    rgb.write_with_encoder(enc).map_err(|e| e.to_string())?;
    let tmp = out.with_extension("tmp");
    std::fs::write(&tmp, buf.into_inner()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, out).map_err(|e| e.to_string())?;
    Ok(())
}

/// 生成失败时回原图（对齐 server.py 行为）；带并发去重（singleflight），避免同图重复解码
pub async fn thumb_bytes(state: &AppState, p: PathBuf, mtime: f64, size: u64) -> Result<Vec<u8>, Vec<u8>> {
    let key = md5_key(&p, mtime, size);
    let out = state.thumbs_dir().join(format!("{key}.jpg"));
    if out.is_file() {
        if let Ok(b) = tokio::fs::read(&out).await {
            return Ok(b);
        }
    }

    enum Role {
        Leader(std::sync::Arc<tokio::sync::Notify>),
        Follower(std::sync::Arc<tokio::sync::Notify>),
    }

    let role = {
        let mut map = state.thumb_inflight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = map.get(&key) {
            Role::Follower(n.clone())
        } else {
            let n = std::sync::Arc::new(tokio::sync::Notify::new());
            map.insert(key.clone(), n.clone());
            Role::Leader(n)
        }
    };

    match role {
        Role::Follower(notify) => {
            notify.notified().await;
            if let Ok(b) = tokio::fs::read(&out).await {
                return Ok(b);
            }
            Err(tokio::fs::read(&p).await.unwrap_or_default())
        }
        Role::Leader(notify) => {
            struct InflightGuard {
                state: AppState,
                key: String,
                notify: std::sync::Arc<tokio::sync::Notify>,
            }
            impl Drop for InflightGuard {
                fn drop(&mut self) {
                    let mut map = self.state.thumb_inflight.lock().unwrap_or_else(|e| e.into_inner());
                    map.remove(&self.key);
                    self.notify.notify_waiters();
                }
            }
            let _guard = InflightGuard {
                state: state.clone(),
                key: key.clone(),
                notify,
            };
            if !out.is_file() {
                let _ = tokio::fs::create_dir_all(state.thumbs_dir()).await;
                let out2 = out.clone();
                let p2 = p.clone();
                let r = tauri::async_runtime::spawn_blocking(move || generate(&p2, &out2)).await;
                match r {
                    Ok(Ok(())) => {}
                    _ => return Err(tokio::fs::read(&p).await.unwrap_or_default()),
                }
            }
            match tokio::fs::read(&out).await {
                Ok(b) => Ok(b),
                Err(_) => Err(tokio::fs::read(&p).await.unwrap_or_default()),
            }
        }
    }
}

/// 游戏目录定位：Subfolder = 根目录下的独立游戏文件夹（可重命名/删除）；
/// Scatter = 根目录本身即游戏文件夹（散图模式，根目录属于用户配置，不可改名/删除）
pub enum GameLoc {
    Subfolder(PathBuf),
    Scatter(PathBuf),
}

pub fn game_dir_for(state: &AppState, game: &str) -> Option<GameLoc> {
    let roots = state.config.read().unwrap().roots.clone();
    for root in &roots {
        let dir = Path::new(root).join(game);
        if dir.is_dir() {
            return Some(GameLoc::Subfolder(dir));
        }
    }
    for root in &roots {
        let rp = Path::new(root);
        let is_match = rp.is_dir()
            && rp
                .file_name()
                .map(|n| n.to_string_lossy() == game)
                .unwrap_or(false);
        if is_match {
            return Some(GameLoc::Scatter(rp.to_path_buf()));
        }
    }
    None
}

/// 显示名 → 实际目录：优先查别名映射（重命名只改显示名时，文件夹名仍是旧的）
pub fn game_loc_for(state: &AppState, game: &str) -> Option<GameLoc> {
    let aliased = {
        let cfg = state.config.read().unwrap();
        cfg.game_aliases
            .iter()
            .filter(|(_, v)| v.as_str() == game)
            .map(|(k, _)| PathBuf::from(k))
            .find(|p| p.is_dir())
    };
    if let Some(dir) = aliased {
        let roots = state.config.read().unwrap().roots.clone();
        let dl = crate::util::norm_lower(&dir);
        let is_root = roots.iter().any(|r| crate::util::norm_lower(Path::new(r)) == dl);
        return Some(if is_root { GameLoc::Scatter(dir) } else { GameLoc::Subfolder(dir) });
    }
    game_dir_for(state, game)
}

pub fn cover_manual(state: &AppState, game: &str) -> Option<PathBuf> {
    let dir = match game_loc_for(state, game)? {
        GameLoc::Subfolder(d) | GameLoc::Scatter(d) => d,
    };
    for ext in ["jpg", "jpeg", "png", "webp", "bmp"] {
        let p = dir.join(format!("cover.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}
