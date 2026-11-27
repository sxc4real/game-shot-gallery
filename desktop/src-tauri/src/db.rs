//! SQLite：截图索引 + 收藏（schema 与 server.py 1:1）
use rusqlite::Connection;
use std::path::Path;

#[derive(serde::Serialize, Clone)]
pub struct ShotRow {
    pub path: String,
    pub game: String,
    pub mtime: f64,
    pub size: i64,
    pub w: Option<i64>,
    pub h: Option<i64>,
    pub taken_at: Option<String>,
    pub fav: i64,
}

pub fn init(data_dir: &Path) -> Connection {
    let conn = Connection::open(data_dir.join("gallery.db")).expect("open gallery.db");
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
        PRAGMA synchronous=NORMAL;
        PRAGMA busy_timeout=5000;
        CREATE TABLE IF NOT EXISTS shots(
            path     TEXT PRIMARY KEY,
            game     TEXT NOT NULL,
            mtime    REAL,
            size     INTEGER,
            w        INTEGER,
            h        INTEGER,
            taken_at TEXT,
            fav      INTEGER DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_shots_game ON shots(game);
        CREATE INDEX IF NOT EXISTS idx_shots_fav  ON shots(fav);",
    )
    .expect("init schema");
    conn
}

fn row_to_shot(r: &rusqlite::Row) -> rusqlite::Result<ShotRow> {
    Ok(ShotRow {
        path: r.get("path")?,
        game: r.get("game")?,
        mtime: r.get("mtime")?,
        size: r.get("size")?,
        w: r.get("w")?,
        h: r.get("h")?,
        taken_at: r.get("taken_at")?,
        fav: r.get("fav")?,
    })
}

#[derive(serde::Serialize)]
pub struct GameInfo {
    pub name: String,
    pub count: i64,
    pub fav_count: i64,
    pub last_at: Option<String>,
}

pub fn games(conn: &Connection) -> Vec<GameInfo> {
    let mut stmt = conn
        .prepare(
            "SELECT game, COUNT(*) AS cnt, SUM(fav) AS fav_cnt, MAX(taken_at) AS last_at
             FROM shots GROUP BY game",
        )
        .expect("prepare games");
    let rows = stmt
        .query_map([], |r| {
            Ok(GameInfo {
                name: r.get("game")?,
                count: r.get("cnt")?,
                fav_count: r.get::<_, Option<i64>>("fav_cnt")?.unwrap_or(0),
                last_at: r.get("last_at")?,
            })
        })
        .expect("query games");
    rows.filter_map(|r| r.ok()).collect()
}

const SHOT_COLS: &str =
    "SELECT path, game, mtime, size, w, h, taken_at, fav FROM shots";

pub fn shots_of_game(conn: &Connection, game: &str) -> Vec<ShotRow> {
    let mut stmt = conn.prepare(&format!("{SHOT_COLS} WHERE game = ?1")).unwrap();
    let rows = stmt.query_map([game], row_to_shot).unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn favorites(conn: &Connection) -> Vec<ShotRow> {
    let mut stmt = conn.prepare(&format!("{SHOT_COLS} WHERE fav = 1")).unwrap();
    let rows = stmt.query_map([], row_to_shot).unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn all_paths_with_meta(conn: &Connection) -> Vec<(String, String, Option<f64>, i64, i64)> {
    let mut stmt = conn.prepare("SELECT path, game, mtime, size, fav FROM shots").unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get::<_, Option<i64>>(4)?.unwrap_or(0),
            ))
        })
        .unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn delete_game(conn: &Connection, game: &str) -> usize {
    conn.execute("DELETE FROM shots WHERE game = ?1", [game]).unwrap_or(0)
}

pub fn game_exists(conn: &Connection, game: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM shots WHERE game = ?1 LIMIT 1",
        [game],
        |_| Ok(()),
    )
    .is_ok()
}

/// 仅改画廊显示名：截图路径保持不变（本地文件夹不动）
pub fn rename_game_display(conn: &Connection, old: &str, new: &str) -> usize {
    conn.execute(
        "UPDATE shots SET game = ?1 WHERE game = ?2",
        rusqlite::params![new, old],
    )
    .unwrap_or(0)
}

pub fn set_fav(conn: &Connection, path: &str, fav: i64) {
    conn.execute("UPDATE shots SET fav = ?1 WHERE path = ?2", rusqlite::params![fav, path])
        .ok();
}

/// 批量写入（INSERT OR REPLACE，保留 fav），并清理失效行
pub fn apply_scan(conn: &Connection, rows: &[(String, String, f64, i64, Option<i64>, Option<i64>, Option<String>, i64)]) {
    let _ = conn.execute_batch("BEGIN");
    for r in rows {
        let _ = conn.execute(
            "INSERT INTO shots(path,game,mtime,size,w,h,taken_at,fav) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(path) DO UPDATE SET game=excluded.game, mtime=excluded.mtime,
             size=excluded.size, w=excluded.w, h=excluded.h, taken_at=excluded.taken_at, fav=excluded.fav",
            rusqlite::params![r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7],
        );
    }
    let _ = conn.execute_batch("COMMIT");
}

pub fn counts(conn: &Connection) -> (i64, i64) {
    let games: i64 = conn
        .query_row("SELECT COUNT(DISTINCT game) FROM shots", [], |r| r.get(0))
        .unwrap_or(0);
    let shots: i64 = conn
        .query_row("SELECT COUNT(*) FROM shots", [], |r| r.get(0))
        .unwrap_or(0);
    (games, shots)
}

pub fn delete_paths(conn: &Connection, paths: &[String]) {
    let _ = conn.execute_batch("BEGIN");
    for p in paths {
        let _ = conn.execute("DELETE FROM shots WHERE path = ?1", [p]);
    }
    let _ = conn.execute_batch("COMMIT");
}

pub fn latest_shot_of_game(conn: &Connection, game: &str) -> Option<String> {
    conn.query_row(
        "SELECT path FROM shots WHERE game = ?1 ORDER BY taken_at DESC, mtime DESC LIMIT 1",
        [game],
        |r| r.get(0),
    )
    .ok()
}

pub fn all_games(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT DISTINCT game FROM shots ORDER BY game")
        .unwrap();
    let rows = stmt.query_map([], |r| r.get(0)).unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn on_this_day(conn: &Connection, mm_dd: &str, cur_year: &str) -> Vec<ShotRow> {
    let mut stmt = conn
        .prepare(&format!(
            "{SHOT_COLS} WHERE taken_at IS NOT NULL AND substr(taken_at, 6, 5) = ?1 AND substr(taken_at, 1, 4) < ?2 ORDER BY taken_at DESC, mtime DESC"
        ))
        .unwrap();
    let rows = stmt.query_map(rusqlite::params![mm_dd, cur_year], row_to_shot).unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn on_this_month(conn: &Connection, mm: &str, cur_year: &str) -> Vec<ShotRow> {
    let mut stmt = conn
        .prepare(&format!(
            "{SHOT_COLS} WHERE taken_at IS NOT NULL AND substr(taken_at, 6, 2) = ?1 AND substr(taken_at, 1, 4) < ?2 ORDER BY taken_at DESC, mtime DESC"
        ))
        .unwrap();
    let rows = stmt.query_map(rusqlite::params![mm, cur_year], row_to_shot).unwrap();
    rows.filter_map(|r| r.ok()).collect()
}

pub fn on_this_day_counts(conn: &Connection, mm_dd: &str, mm: &str, cur_year: &str) -> (i64, i64) {
    let day_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM shots WHERE taken_at IS NOT NULL AND substr(taken_at, 6, 5) = ?1 AND substr(taken_at, 1, 4) < ?2",
            rusqlite::params![mm_dd, cur_year],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let month_cnt: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM shots WHERE taken_at IS NOT NULL AND substr(taken_at, 6, 2) = ?1 AND substr(taken_at, 1, 4) < ?2",
            rusqlite::params![mm, cur_year],
            |r| r.get(0),
        )
        .unwrap_or(0);
    (day_cnt, month_cnt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_this_day_filters_previous_years() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE shots(path TEXT PRIMARY KEY, game TEXT NOT NULL, mtime REAL, size INTEGER, w INTEGER, h INTEGER, taken_at TEXT, fav INTEGER DEFAULT 0);",
        )
        .unwrap();
        let rows = vec![
            ("a.png".into(), "G1".into(), 1.0, 10, None, None, Some("2024-11-27 10:00".into()), 0),
            ("b.png".into(), "G1".into(), 2.0, 10, None, None, Some("2025-11-27 12:00".into()), 1),
            ("c.png".into(), "G1".into(), 3.0, 10, None, None, Some("2026-11-27 15:00".into()), 0),
            ("d.png".into(), "G2".into(), 4.0, 10, None, None, Some("2025-11-03 08:00".into()), 0),
        ];
        apply_scan(&conn, &rows);

        assert_eq!(on_this_day_counts(&conn, "11-27", "11", "2026"), (2, 3));
        let day = on_this_day(&conn, "11-27", "2026");
        assert_eq!(day.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), vec!["b.png", "a.png"]);
        let month = on_this_month(&conn, "11", "2026");
        assert_eq!(month.len(), 3);
    }
}
