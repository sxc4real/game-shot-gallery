use rusqlite::Connection;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

fn default_home_mode() -> String {
    "sphere".to_string()
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Config {
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub sgdb_key: String,
    /// 用户选择过「最小化到托盘」后，关闭窗口不再弹确认框（兼容旧配置）
    #[serde(default)]
    pub tray_on_close: bool,
    /// 关闭窗口动作记忆：""（按旧字段回退）| "ask" | "tray" | "quit"
    #[serde(default)]
    pub close_action: String,
    /// 首页默认视图模式："sphere"（3D 封面球）| "grid"（平铺网格）
    #[serde(default = "default_home_mode")]
    pub home_mode: String,
    /// 「仅从画廊移除」的游戏名单：扫描时跳过，防止重新扫入
    #[serde(default)]
    pub ignored_games: Vec<String>,
    /// 置顶游戏名单：在游戏库中优先显示
    #[serde(default)]
    pub pinned_games: Vec<String>,
    /// 显示名映射：游戏目录（绝对路径）→ 画廊内显示名。
    /// 重命名只改显示名、不动本地文件夹，扫描时据此还原显示名。
    #[serde(default)]
    pub game_aliases: HashMap<String, String>,
}

impl Config {
    /// 解析有效的关闭窗口行为："ask" | "tray" | "quit"
    pub fn resolved_close_action(&self) -> &str {
        match self.close_action.as_str() {
            "tray" => "tray",
            "quit" => "quit",
            "ask" => "ask",
            _ if self.tray_on_close => "tray",
            _ => "ask",
        }
    }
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
    /// 本次启动生成的随机会话令牌，防止跨站/未授权访问本地端口
    pub token: String,
    pub config: RwLock<Config>,
    /// 串行化 config.json 的 read-modify-save-write，防止并发更新互相覆盖
    pub config_tx: Mutex<()>,
    pub db: Mutex<Connection>,
    pub scan: Mutex<ScanStatus>,
    pub cover: Mutex<CoverStatus>,
    pub pick: Mutex<PickStatus>,
    /// 缩略图生成并发去重表（singleflight）
    pub thumb_inflight: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    /// 图库变更版本号（扫描新增/删图/改名/置顶等会递增，供前端感知自动刷新）
    pub revision: std::sync::atomic::AtomicU64,
    /// 根目录监听配置代数（roots 变更时递增以重启监听线程）
    pub watcher_gen: std::sync::atomic::AtomicU64,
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
    pub fn revision(&self) -> u64 {
        self.revision.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn bump_revision(&self) -> u64 {
        self.revision.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }
    pub fn watcher_gen(&self) -> u64 {
        self.watcher_gen.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn bump_watcher_gen(&self) -> u64 {
        self.watcher_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }
    /// 获取 SQLite 连接锁（若曾发生锁中毒则恢复，避免级联 panic）
    pub fn lock_db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// 原子更新并持久化 config.json
    pub fn update_config<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut Config) -> R,
    {
        let _tx = self.config_tx.lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = self.config.read().unwrap_or_else(|e| e.into_inner()).clone();
        let res = f(&mut cfg);
        config::save(&self.data_dir, &cfg);
        *self.config.write().unwrap_or_else(|e| e.into_inner()) = cfg;
        res
    }
}

fn gen_session_token() -> String {
    let mut buf = [0u8; 16];
    if getrandom::getrandom(&mut buf).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let fallback = crate::util::md5_hex(&format!("{nanos}-{}", std::process::id()));
        return fallback;
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// 数据目录：优先 GSG_DATA；否则 exe 旁 data\（绿色便携）；不可写时回退 %APPDATA%\game-shot-gallery
pub fn resolve_data_dir() -> PathBuf {
    if let Ok(s) = std::env::var("GSG_DATA") {
        let p = PathBuf::from(s);
        if std::fs::create_dir_all(&p).is_ok() {
            return p;
        }
    }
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
        token: gen_session_token(),
        config: RwLock::new(cfg),
        config_tx: Mutex::new(()),
        db: Mutex::new(conn),
        scan: Mutex::new(ScanStatus::default()),
        cover: Mutex::new(CoverStatus::default()),
        pick: Mutex::new(PickStatus::default()),
        thumb_inflight: Mutex::new(HashMap::new()),
        revision: std::sync::atomic::AtomicU64::new(1),
        watcher_gen: std::sync::atomic::AtomicU64::new(1),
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
        let tmp = data_dir.join("config.json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(cfg) {
            if std::fs::write(&tmp, s).is_ok() {
                if std::fs::rename(&tmp, &p).is_err() {
                    let _ = std::fs::remove_file(&p);
                    let _ = std::fs::rename(&tmp, &p);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_32_hex_chars() {
        let t = gen_session_token();
        assert_eq!(t.len(), 32);
        assert!(t.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn close_action_resolves_legacy_and_explicit() {
        let mut c = Config::default();
        assert_eq!(c.resolved_close_action(), "ask");
        c.tray_on_close = true;
        assert_eq!(c.resolved_close_action(), "tray");
        c.close_action = "quit".into();
        assert_eq!(c.resolved_close_action(), "quit");
        c.close_action = "ask".into();
        assert_eq!(c.resolved_close_action(), "ask");
    }
}
