# -*- coding: utf-8 -*-
"""游戏截图画廊 — 本地轻量服务（标准库 + Pillow + pypinyin）。

用法:
    python server.py [--port 8787] [--no-browser]

数据都落在 ./data/ 下（SQLite 索引、缩略图缓存、封面缓存、config.json）。
截图组织约定: 根目录下每个子文件夹 = 一个游戏；根目录下的散图归属根目录名。
"""
import argparse
import hashlib
import json
import re
import sqlite3
import sys
import threading
import time
import urllib.parse
import urllib.request
import webbrowser
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from PIL import Image, ImageOps
from pypinyin import lazy_pinyin

try:  # Windows 控制台中文
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

ROOT = Path(__file__).resolve().parent
DATA = ROOT / "data"
THUMBS = DATA / "thumbs"
COVERS = DATA / "covers"
DB_PATH = DATA / "gallery.db"
CONFIG_PATH = DATA / "config.json"
COVER_META_PATH = COVERS / "meta.json"

PORT_DEFAULT = 8787
IMAGE_EXTS = {".jpg", ".jpeg", ".png", ".webp", ".bmp"}
THUMB_LONG_EDGE = 640

_db_lock = threading.Lock()
_conn = None          # sqlite3.Connection，配合 _db_lock 串行使用
_config_lock = threading.Lock()

scan_status = {"running": False, "done": 0, "total": 0, "current": ""}
cover_status = {"running": False, "done": 0, "total": 0, "current": "", "found": 0}
pick_status = {"running": False, "path": "", "error": ""}

scan_lock = threading.Lock()
cover_lock = threading.Lock()
pick_lock = threading.Lock()


# ---------------------------------------------------------------- config / db
def load_config() -> dict:
    with _config_lock:
        try:
            cfg = json.loads(CONFIG_PATH.read_text("utf-8"))
        except Exception:
            cfg = {}
    cfg.setdefault("roots", [])
    cfg.setdefault("sgdb_key", "")
    return cfg


def save_config(cfg: dict) -> None:
    with _config_lock:
        DATA.mkdir(parents=True, exist_ok=True)
        CONFIG_PATH.write_text(json.dumps(cfg, ensure_ascii=False, indent=2), "utf-8")


def init_db() -> None:
    global _conn
    DATA.mkdir(parents=True, exist_ok=True)
    _conn = sqlite3.connect(str(DB_PATH), check_same_thread=False)
    _conn.row_factory = sqlite3.Row
    with _db_lock:
        _conn.executescript(
            """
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
            CREATE INDEX IF NOT EXISTS idx_shots_fav  ON shots(fav);
            """
        )
        _conn.commit()


# ---------------------------------------------------------------- helpers
def natural_key(s: str):
    """文件名自然排序: abc2 < abc10"""
    return [(0, int(t)) if t.isdigit() else (1, t.lower()) for t in re.split(r"(\d+)", s)]


def pinyin_key(s: str) -> str:
    return "".join(lazy_pinyin(s)).lower()


def safe_image_path(raw: str):
    """把 query 里的路径解析并校验必须位于配置的根目录之内，防穿越。"""
    p = Path(urllib.parse.unquote(raw))
    try:
        rp = p.resolve()
    except Exception:
        return None
    if not rp.is_file():
        return None
    for root in load_config()["roots"]:
        try:
            rootp = Path(root).resolve()
        except Exception:
            continue
        if str(rp).lower().startswith(str(rootp).lower() + "\\") or rp == rootp:
            return rp
    return None


def read_image_meta(p: Path):
    """返回 (w, h, taken_at)；taken_at 优先 EXIF 拍摄时间，否则文件修改时间。"""
    st = p.stat()
    fallback = datetime.fromtimestamp(st.st_mtime).strftime("%Y-%m-%d %H:%M:%S")
    taken = fallback
    try:
        with Image.open(p) as im:
            w, h = im.size
            exif = im.getexif()
            dt = None
            try:
                dt = exif.get_ifd(0x8769).get(36867)      # Exif DateTimeOriginal
            except Exception:
                pass
            if not dt:
                dt = exif.get(306)                        # Image DateTime
            if dt:
                dt = str(dt).strip().replace(":", "-", 2).split(".")[0]
                if len(dt) >= 19:
                    dt = dt[:19]
                taken = dt if len(dt) == 19 else fallback
            return w, h, taken
    except Exception:
        return None, None, fallback


def game_dir(game: str):
    """游戏文件夹路径 = 任一根目录下同名的直接子目录。"""
    for root in load_config()["roots"]:
        cand = Path(root) / game
        if cand.is_dir():
            return cand
    return None


def cover_hash(game: str) -> str:
    return hashlib.md5(game.encode("utf-8")).hexdigest()


def load_cover_meta() -> dict:
    try:
        return json.loads(COVER_META_PATH.read_text("utf-8"))
    except Exception:
        return {}


def save_cover_meta(meta: dict) -> None:
    COVERS.mkdir(parents=True, exist_ok=True)
    COVER_META_PATH.write_text(json.dumps(meta, ensure_ascii=False, indent=2), "utf-8")


# ---------------------------------------------------------------- scan
def scan_worker() -> None:
    cfg = load_config()
    found = []  # (path, game)
    cover_names = {"cover.jpg", "cover.jpeg", "cover.png", "cover.webp", "cover.bmp"}
    cover_paths = set()  # 游戏目录根部的手动封面，不算截图
    for root in cfg["roots"]:
        rootp = Path(root)
        if not rootp.is_dir():
            continue
        for name in cover_names:
            cover_paths.add(str((rootp / name).resolve()).lower())
        try:
            children = sorted(rootp.iterdir())
        except OSError:
            continue
        root_game = rootp.name or "未分类"
        for child in children:
            if child.name.startswith((".", "$")):
                continue
            if child.is_dir():
                for name in cover_names:
                    cover_paths.add(str((child / name).resolve()).lower())
                for p in child.rglob("*"):
                    if p.is_file() and p.suffix.lower() in IMAGE_EXTS and not p.name.startswith("."):
                        rp = str(p.resolve())
                        if rp.lower() in cover_paths:
                            continue
                        found.append((rp, child.name))
            elif child.is_file() and child.suffix.lower() in IMAGE_EXTS and not child.name.startswith("."):
                rp = str(child.resolve())
                if rp.lower() in cover_paths:
                    continue
                found.append((rp, root_game))

    with scan_lock:
        scan_status.update(running=True, done=0, total=len(found), current="")

    known = {}
    with _db_lock:
        for row in _conn.execute("SELECT path, mtime, size, fav FROM shots"):
            known[row["path"]] = row
    to_insert, seen = [], set()
    for i, (path, game) in enumerate(found, 1):
        seen.add(path)
        try:
            st = Path(path).stat()
        except OSError:
            continue
        old = known.get(path)
        if old and abs((old["mtime"] or 0) - st.st_mtime) < 1 and (old["size"] or 0) == st.st_size:
            pass  # 未变化，跳过
        else:
            w, h, taken = read_image_meta(Path(path))
            fav = old["fav"] if old else 0
            to_insert.append((path, game, st.st_mtime, st.st_size, w, h, taken, fav))
        if i % 20 == 0 or i == len(found):
            with scan_lock:
                scan_status["done"] = i
                scan_status["current"] = Path(path).parent.name

    with _db_lock:
        _conn.executemany(
            "INSERT INTO shots(path,game,mtime,size,w,h,taken_at,fav) VALUES(?,?,?,?,?,?,?,?) "
            "ON CONFLICT(path) DO UPDATE SET game=excluded.game, mtime=excluded.mtime, "
            "size=excluded.size, w=excluded.w, h=excluded.h, taken_at=excluded.taken_at, fav=excluded.fav",
            to_insert,
        )
        # 清掉已不在任何配置根目录下 / 已被删除的记录
        root_lowers = [str(Path(r).resolve()).lower() + "\\" for r in cfg["roots"] if Path(r).exists()]
        stale = []
        for row in _conn.execute("SELECT path FROM shots"):
            pl = row["path"].lower()
            if pl in cover_paths:
                stale.append((row["path"],))
            elif not any(pl.startswith(rl) for rl in root_lowers):
                stale.append((row["path"],))
            elif not Path(row["path"]).exists():
                stale.append((row["path"],))
        _conn.executemany("DELETE FROM shots WHERE path=?", stale)
        _conn.commit()

    with scan_lock:
        scan_status.update(running=False, current="")


def start_scan() -> bool:
    with scan_lock:
        if scan_status["running"]:
            return False
        scan_status["running"] = True
    threading.Thread(target=scan_worker, daemon=True).start()
    return True


# ---------------------------------------------------------------- covers
def manual_cover_file(game: str):
    for root in load_config()["roots"]:
        # 情形一：根目录下的同名子文件夹
        gdir = Path(root) / game
        if gdir.is_dir():
            for ext in (".jpg", ".jpeg", ".png", ".webp", ".bmp"):
                p = gdir / f"cover{ext}"
                if p.is_file():
                    return p
        # 情形二：根目录本身即游戏文件夹（散图模式）
        if Path(root).name == game and Path(root).is_dir():
            for ext in (".jpg", ".jpeg", ".png", ".webp", ".bmp"):
                p = Path(root) / f"cover{ext}"
                if p.is_file():
                    return p
    return None


def fallback_cover_file(game: str) -> Path:
    """用该游戏最新一张截图居中裁 2:3 生成海报，缓存到 data/covers/。"""
    out = COVERS / f"{cover_hash(game)}.jpg"
    if out.is_file():
        return out
    with _db_lock:
        row = _conn.execute(
            "SELECT path FROM shots WHERE game=? ORDER BY taken_at DESC, mtime DESC LIMIT 1", (game,)
        ).fetchone()
    if not row:
        return None
    COVERS.mkdir(parents=True, exist_ok=True)
    with Image.open(row["path"]) as im:
        im = ImageOps.exif_transpose(im).convert("RGB")
        w, h = im.size
        target = 2 / 3
        if w / h > target:  # 太宽 → 裁两侧
            nw = int(h * target)
            box = ((w - nw) // 2, 0, (w + nw) // 2, h)
        else:               # 太高 → 裁上下
            nh = int(w / target)
            box = (0, (h - nh) // 2, w, (h + nh) // 2)
        im = im.crop(box)
        if im.height > 900:
            im = im.resize((int(im.width * 900 / im.height), 900), Image.LANCZOS)
        tmp = out.with_suffix(".tmp")
        im.save(tmp, "JPEG", quality=88)
        tmp.replace(out)
    meta = load_cover_meta()
    meta[cover_hash(game)] = {"game": game, "source": "fallback"}
    save_cover_meta(meta)
    return out


def http_json(url: str, key: str, timeout: int = 12):
    req = urllib.request.Request(url, headers={"Authorization": f"Bearer {key}", "User-Agent": "game-shot-gallery/1.0"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def sgdb_pick_poster(term: str, key: str):
    """SteamGridDB: 搜索 → 选竖版海报(600x900)优先，否则最高分横版。返回图片 URL 或 None。"""
    try:
        r = http_json("https://www.steamgriddb.com/api/v2/search/autocomplete/" + urllib.parse.quote(term), key)
        data = (r or {}).get("data") or []
        if not data:
            return None
        gid = data[0]["id"]
        g = http_json(f"https://www.steamgriddb.com/api/v2/grids/game/{gid}", key)
        grids = (g or {}).get("data") or []
        if not grids:
            return None
        vert = [x for x in grids if (x.get("height") or 0) > (x.get("width") or 0)]
        pool = sorted(vert or grids, key=lambda x: x.get("score") or 0, reverse=True)
        return pool[0].get("url")
    except Exception:
        return None


def covers_worker(games) -> None:
    key = load_config()["sgdb_key"].strip()
    meta = load_cover_meta()
    done = found = 0
    with cover_lock:
        cover_status.update(running=True, done=0, total=len(games), current="", found=0)
    for game in games:
        with cover_lock:
            cover_status["current"] = game
        h = cover_hash(game)
        if manual_cover_file(game):
            meta[h] = {"game": game, "source": "manual"}
            done += 1
            continue
        if meta.get(h, {}).get("source") == "sgdb" and (COVERS / f"{h}.jpg").is_file():
            done += 1
            continue
        if not key:
            done += 1
            continue
        url = sgdb_pick_poster(game, key)
        if url:
            try:
                req = urllib.request.Request(url, headers={"User-Agent": "game-shot-gallery/1.0"})
                with urllib.request.urlopen(req, timeout=25) as resp:
                    blob = resp.read()
                tmp = COVERS / f"{h}.tmp"
                tmp.write_bytes(blob)
                with Image.open(tmp) as im:  # 校验确实是图
                    im.verify()
                tmp.replace(COVERS / f"{h}.jpg")
                meta[h] = {"game": game, "source": "sgdb"}
                found += 1
            except Exception:
                pass
        done += 1
        with cover_lock:
            cover_status["done"] = done
    save_cover_meta(meta)
    with cover_lock:
        cover_status.update(running=False, current="", done=done, found=found)


def start_covers_refetch() -> bool:
    with cover_lock:
        if cover_status["running"]:
            return False
    with _db_lock:
        games = [r["game"] for r in _conn.execute("SELECT DISTINCT game FROM shots ORDER BY game")]
    threading.Thread(target=covers_worker, args=(games,), daemon=True).start()
    return True


# ---------------------------------------------------------------- 文件夹选择（原生对话框）
def pick_folder_worker() -> None:
    """在工作线程里弹系统目录选择框（tkinter 生命周期完全限定在本线程内）。"""
    try:
        import tkinter as tk
        from tkinter import filedialog

        root = tk.Tk()
        root.withdraw()
        try:
            root.attributes("-topmost", True)
            root.lift()
            root.focus_force()
        except Exception:
            pass
        path = filedialog.askdirectory(title="选择截图根目录（其下每个子文件夹 = 一个游戏）")
        root.destroy()
        with pick_lock:
            pick_status["path"] = (path or "").replace("/", "\\")
            pick_status["running"] = False
    except Exception as e:
        with pick_lock:
            pick_status["error"] = str(e)
            pick_status["running"] = False


def start_pick_folder() -> bool:
    with pick_lock:
        if pick_status["running"]:
            return False
        pick_status.update(running=True, path="", error="")
    threading.Thread(target=pick_folder_worker, daemon=True).start()
    return True


# ---------------------------------------------------------------- handler
class Handler(BaseHTTPRequestHandler):
    server_version = "GameShotGallery/1.0"

    def log_message(self, fmt, *args):  # 安静一点
        pass

    # ---- 基础响应
    def _json(self, obj, code=200):
        blob = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(blob)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(blob)

    def _file(self, p: Path, mime: str = "", cache: bool = False):
        try:
            blob = p.read_bytes()
        except OSError:
            return self._json({"error": "read failed"}, 404)
        if not mime:
            mime = {
                ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8",
                ".css": "text/css; charset=utf-8", ".svg": "image/svg+xml",
                ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".png": "image/png",
                ".webp": "image/webp", ".bmp": "image/bmp", ".ico": "image/x-icon",
            }.get(p.suffix.lower(), "application/octet-stream")
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(blob)))
        if p.suffix.lower() in (".html", ".js", ".css"):
            self.send_header("Cache-Control", "no-store")   # 本地小文件，始终取最新
        elif cache:
            self.send_header("Cache-Control", "public, max-age=604800, immutable")
        self.end_headers()
        self.wfile.write(blob)

    def _body(self):
        try:
            n = int(self.headers.get("Content-Length") or 0)
            return json.loads(self.rfile.read(n).decode("utf-8")) if n else {}
        except Exception:
            return {}

    # ---- GET
    def do_GET(self):
        try:
            self._route_get()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as e:
            try:
                self._json({"error": str(e)}, 500)
            except Exception:
                pass

    def _route_get(self):
        parsed = urllib.parse.urlparse(self.path)
        path = parsed.path
        qs = urllib.parse.parse_qs(parsed.query)

        if path in ("/", "/index.html"):
            return self._file(ROOT / "static" / "index.html")
        if path in ("/app.js", "/style.css", "/favicon.svg"):
            return self._file(ROOT / "static" / path.lstrip("/"))  # 不缓存，便于更新

        if path == "/api/games":
            return self._api_games(qs)
        if path.startswith("/api/games/") and path.endswith("/shots"):
            name = urllib.parse.unquote(path[len("/api/games/"):-len("/shots")])
            return self._api_shots(name, qs)
        if path == "/api/favorites":
            return self._api_favorites()
        if path == "/api/settings":
            cfg = load_config()
            return self._json({"roots": cfg["roots"], "sgdb_key": cfg["sgdb_key"]})
        if path == "/api/scan/status":
            with scan_lock:
                return self._json(dict(scan_status))
        if path == "/api/covers/status":
            with cover_lock:
                return self._json(dict(cover_status))
        if path == "/api/pick-folder/status":
            with pick_lock:
                return self._json(dict(pick_status))
        if path == "/thumb":
            return self._serve_thumb(qs.get("path", [""])[0])
        if path == "/image":
            p = safe_image_path(qs.get("path", [""])[0])
            if not p:
                return self._json({"error": "not allowed"}, 403)
            return self._file(p, cache=True)
        if path == "/cover":
            return self._serve_cover(urllib.parse.unquote(qs.get("game", [""])[0]))
        return self._json({"error": "not found"}, 404)

    # ---- POST
    def do_POST(self):
        try:
            self._route_post()
        except (BrokenPipeError, ConnectionResetError):
            pass
        except Exception as e:
            try:
                self._json({"error": str(e)}, 500)
            except Exception:
                pass

    def _route_post(self):
        path = urllib.parse.urlparse(self.path).path
        body = self._body()
        if path == "/api/fav":
            p = safe_image_path(str(body.get("path", "")))
            if not p:
                return self._json({"error": "not allowed"}, 403)
            fav = 1 if body.get("fav") else 0
            with _db_lock:
                _conn.execute("UPDATE shots SET fav=? WHERE path=?", (fav, str(p)))
                _conn.commit()
            return self._json({"ok": True, "fav": bool(fav)})
        if path == "/api/scan":
            return self._json({"ok": start_scan()})
        if path == "/api/settings":
            cfg = load_config()
            if isinstance(body.get("roots"), list):
                cfg["roots"] = [str(r) for r in body["roots"] if str(r).strip()]
            if "sgdb_key" in body:
                cfg["sgdb_key"] = str(body.get("sgdb_key") or "").strip()
            save_config(cfg)
            return self._json({"ok": True})
        if path == "/api/covers/refetch":
            return self._json({"ok": start_covers_refetch()})
        if path == "/api/pick-folder":
            started = start_pick_folder()
            return self._json({"ok": started}, 200 if started else 409)
        return self._json({"error": "not found"}, 404)

    # ---- 业务
    def _api_games(self, qs):
        sort = (qs.get("sort") or ["time"])[0]
        with _db_lock:
            rows = _conn.execute(
                "SELECT game, COUNT(*) AS cnt, SUM(fav) AS fav_cnt, MAX(taken_at) AS last_at "
                "FROM shots GROUP BY game"
            ).fetchall()
        games = [
            {"name": r["game"], "count": r["cnt"], "fav_count": r["fav_cnt"] or 0, "last_at": r["last_at"]}
            for r in rows
        ]
        if sort == "name":
            games.sort(key=lambda g: pinyin_key(g["name"]))
        else:
            games.sort(key=lambda g: (g["last_at"] or "", g["name"]), reverse=True)
        return self._json({"games": games})

    def _shot_rows(self, where, args):
        with _db_lock:
            rows = _conn.execute(
                f"SELECT path, game, mtime, size, w, h, taken_at, fav FROM shots WHERE {where}", args
            ).fetchall()
        return [dict(r) for r in rows]

    def _api_shots(self, name, qs):
        sort = (qs.get("sort") or ["time"])[0]
        fav_only = (qs.get("fav") or ["0"])[0] == "1"
        shots = self._shot_rows("game=?", (name,))
        if fav_only:
            shots = [s for s in shots if s["fav"]]
        if sort == "name":
            shots.sort(key=lambda s: natural_key(Path(s["path"]).name))
        else:
            shots.sort(key=lambda s: (s["taken_at"] or "", s["mtime"] or 0), reverse=True)
        return self._json({"game": name, "shots": shots})

    def _api_favorites(self):
        shots = self._shot_rows("fav=1", ())
        shots.sort(key=lambda s: (s["taken_at"] or "", s["mtime"] or 0), reverse=True)
        return self._json({"shots": shots})

    def _serve_thumb(self, raw):
        p = safe_image_path(raw)
        if not p:
            return self._json({"error": "not allowed"}, 403)
        try:
            st = p.stat()
        except OSError:
            return self._json({"error": "gone"}, 404)
        key = hashlib.md5(f"{p}|{st.st_mtime}|{st.st_size}".encode("utf-8")).hexdigest() + ".jpg"
        out = THUMBS / key
        if not out.is_file():
            THUMBS.mkdir(parents=True, exist_ok=True)
            try:
                with Image.open(p) as im:
                    im = ImageOps.exif_transpose(im)
                    if im.mode not in ("RGB", "L"):
                        im = im.convert("RGB")
                    im.thumbnail((THUMB_LONG_EDGE, THUMB_LONG_EDGE), Image.LANCZOS)
                    tmp = out.with_suffix(".tmp")
                    im.save(tmp, "JPEG", quality=88)
                    tmp.replace(out)
            except Exception:
                return self._file(p)  # 缩略图失败直接回原图
        return self._file(out, "image/jpeg", cache=True)

    def _serve_cover(self, game):
        if not game:
            return self._json({"error": "no game"}, 404)
        m = manual_cover_file(game)
        if m:
            return self._file(m, cache=True)
        cached = COVERS / f"{cover_hash(game)}.jpg"
        if cached.is_file():
            return self._file(cached, "image/jpeg", cache=True)
        f = fallback_cover_file(game)
        if f:
            return self._file(f, "image/jpeg", cache=True)
        return self._json({"error": "no shots"}, 404)


# ---------------------------------------------------------------- main
def open_browser(url):
    time.sleep(0.8)
    try:
        webbrowser.open(url)
    except Exception:
        pass


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=PORT_DEFAULT)
    ap.add_argument("--no-browser", action="store_true")
    args = ap.parse_args()

    init_db()
    DATA.mkdir(parents=True, exist_ok=True)
    COVERS.mkdir(parents=True, exist_ok=True)

    url = f"http://127.0.0.1:{args.port}"
    try:
        httpd = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    except OSError:
        print(f"[i] 端口 {args.port} 已有画廊在运行，直接打开浏览器: {url}")
        if not args.no_browser:
            webbrowser.open(url)
        return
    httpd.daemon_threads = True

    print(f"[√] 游戏截图画廊已启动: {url}   （关闭本窗口即退出）")
    if not args.no_browser:
        threading.Thread(target=open_browser, args=(url,), daemon=True).start()
    start_scan()
    httpd.serve_forever()


if __name__ == "__main__":
    main()
