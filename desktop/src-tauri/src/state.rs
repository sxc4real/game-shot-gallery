use rusqlite::Connection;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Config {
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub sgdb_key: String,
    /// 用户选择过「最小化到托盘」后，关闭窗口不再弹确认框
    #[serde(default)]
    pub tray_on_close: bool,
    /// 「仅从画廊移除」的游戏名单：扫描时跳过，防止重新扫入
    #[serde(default)]
    pub ignored_games: Vec<String>,
    /// 显示名映射：游戏目录（绝对路径）→ 画廊内显示名。
    /// 重命名只改显示名、不动本地文件夹，扫描时据此还原显示名。
    #[serde(default)]
    pub game_aliases: HashMap<String, String>,
}

#[derive(Default, Clone)]
pub struct ScanStatus {
    pub running: bool,
    pub done: u32,
    pub total: u32,
    pub current: String,
}

impl ScanStatus {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "running": self.running, "done": self.done,
            "total": self.total, "current": self.current,
        })
    }
}

#[derive(Default, Clone)]
pub struct CoverStatus {
    pub running: bool,
    pub done: u32,
    pub total: u32,
    pub current: String,
    pub found: u32,
    pub missed: u32,
    /// 命中「近期已确认无匹配」缓存而跳过的数量
    pub skipped: u32,
    pub last_error: String,
}

impl CoverStatus {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "running": self.running, "done": self.done,
            "total": self.total, "current": self.current, "found": self.found,
            "missed": self.missed, "skipped": self.skipped, "last_error": self.last_error,
        })
    }
}

#[derive(Default, Clone)]
pub struct PickStatus {
    pub running: bool,
    pub path: String,
    pub error: String,
}

impl PickStatus {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "running": self.running, "path": self.path, "error": self.error,
        })
    }
}

pub struct Inner {
    pub data_dir: PathBuf,
    /// 开发期磁盘覆盖（serve 磁盘上的 static/，热改前端）；None = 内嵌
    pub static_dir: Option<PathBuf>,
    pub config: RwLock<Config>,
    pub db: Mutex<Connection>,
    pub scan: Mutex<ScanStatus>,
    pub cover: Mutex<CoverStatus>,
    pub pick: Mutex<PickStatus>,
    pub http: reqwest::Client,
    pub app: RwLock<Option<tauri::AppHandle>>,
}

pub type AppState = Arc<Inner>;

impl Inner {
    pub fn covers_dir(&self) -> PathBuf {
        self.data_dir.join("covers")
    }
    pub fn thumbs_dir(&self) -> PathBuf {
        self.data_dir.join("thumbs")
    }
}

/// 数据目录：exe 旁 data\（绿色便携）；不可写时回退 %APPDATA%\game-shot-gallery
pub fn resolve_data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let d = parent.join("data");
            if std::fs::create_dir_all(&d).is_ok() {
                return d;
            }
        }
    }
    let d = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("game-shot-gallery");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// 开发布局自动探测：target/debug → 上溯 4 级到项目根，其下 static/ 存在则用磁盘版
pub fn resolve_static_dir() -> Option<PathBuf> {
    if let Ok(s) = std::env::var("GSG_STATIC") {
        let p = PathBuf::from(s);
        if p.is_dir() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let cand = exe.parent()?.ancestors().nth(4)?.join("static");
    cand.is_dir().then_some(cand)
}

pub fn init() -> AppState {
    let data_dir = resolve_data_dir();
    let static_dir = resolve_static_dir();
    let cfg = config::load(&data_dir);
    let conn = crate::db::init(&data_dir);
    let _ = std::fs::create_dir_all(data_dir.join("thumbs"));
    let _ = std::fs::create_dir_all(data_dir.join("covers"));
    let http = reqwest::Client::builder()
        .user_agent("game-shot-gallery/1.0")
        .connect_timeout(std::time::Duration::from_secs(8))
        .pool_max_idle_per_host(16)
        .pool_idle_timeout(std::time::Duration::from_secs(90))
        .tcp_nodelay(true)
        .build()
        .expect("reqwest client");
    eprintln!(
        "[√] 数据目录: {}   静态资源: {}",
        data_dir.display(),
        static_dir
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "内嵌".into())
    );
    Arc::new(Inner {
        data_dir,
        static_dir,
        config: RwLock::new(cfg),
        db: Mutex::new(conn),
        scan: Mutex::new(ScanStatus::default()),
        cover: Mutex::new(CoverStatus::default()),
        pick: Mutex::new(PickStatus::default()),
        http,
        app: RwLock::new(None),
    })
}

pub mod config {
    use super::Config;
    use std::path::Path;

    pub fn load(data_dir: &Path) -> Config {
        let p = data_dir.join("config.json");
        match std::fs::read_to_string(&p) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(_) => Config::default(),
        }
    }

    pub fn save(data_dir: &Path, cfg: &Config) {
        let p = data_dir.join("config.json");
        if let Ok(s) = serde_json::to_string_pretty(cfg) {
            let _ = std::fs::write(p, s);
        }
    }
}
