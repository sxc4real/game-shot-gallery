# -*- coding: utf-8 -*-
"""API 级测试：右键菜单四接口（打开文件夹/自定义封面/重命名/删除）
输出直写 _e2e/api_test_result.txt；75 秒无进展自动转储调用栈退出（定位挂起）。
"""
import faulthandler
import io
import json
import os
import subprocess
import sys
import time
import urllib.request
import urllib.error

LOG = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "api_test_result.txt"),
           "w", encoding="utf-8")
def out(msg):
    LOG.write(msg + "\n")
    LOG.flush()

faulthandler.dump_traceback_later(75, exit=True)

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DATA = os.path.join(ROOT, "desktop", "src-tauri", "target", "debug", "data")
SAMPLE = os.path.join(ROOT, "_sample_shots")
EXE = os.path.join(ROOT, "desktop", "src-tauri", "target", "debug", "game-shot-gallery.exe")
BASE = "http://127.0.0.1:8787"
MP_BOUNDARY = "----gsgtest"

def build_multipart(name, file_bytes):
    b = MP_BOUNDARY
    head = (f"--{b}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\n{name}\r\n"
            f"--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"cover.png\"\r\n"
            "Content-Type: image/png\r\n\r\n").encode()
    return head + file_bytes + f"\r\n--{b}--\r\n".encode()

results = []
def ok(name, cond, detail=""):
    results.append((name, cond))
    out(f"{'[OK]' if cond else '[FAIL]'} {name} {detail}")

def post(path, body):
    req = urllib.request.Request(BASE + path, data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"}, method="POST")
    try:
        return json.loads(urllib.request.urlopen(req, timeout=15).read().decode())
    except urllib.error.HTTPError as e:
        return json.loads(e.read().decode())

def get(path):
    return json.loads(urllib.request.urlopen(BASE + path, timeout=15).read().decode())

def wait_ready():
    for _ in range(40):
        time.sleep(0.5)
        try:
            get("/api/scan/status")
            return
        except Exception:
            pass

# ── 启动（样例数据全新）────────────────────────
out("== 启动应用 ==")
subprocess.run(["taskkill", "/IM", "game-shot-gallery.exe", "/F"], capture_output=True)
time.sleep(1)
os.makedirs(DATA, exist_ok=True)
with open(os.path.join(DATA, "config.json"), "w", encoding="utf-8") as f:
    json.dump({"roots": [SAMPLE], "sgdb_key": "", "ignored_games": []}, f, ensure_ascii=False, indent=2)
for f in ("gallery.db", "gallery.db-wal", "gallery.db-shm"):
    try: os.remove(os.path.join(DATA, f))
    except OSError: pass
p = subprocess.Popen([EXE], cwd=os.path.dirname(EXE),
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
wait_ready()
time.sleep(2)
out("== 应用就绪 ==")

# 生成测试图片
from PIL import Image, ImageDraw
def make_png_bytes(color):
    buf = io.BytesIO()
    img = Image.new("RGB", (400, 300), color)
    d = ImageDraw.Draw(img)
    d.rectangle([10, 10, 390, 290], outline=(255, 255, 255))
    img.save(buf, "PNG")
    return buf.getvalue()

# ── T-A 自定义封面 ──────────────────────────────
out("== T-A 自定义封面 ==")
cover_path = os.path.join(SAMPLE, "Hollow Knight", "cover.jpg")
if os.path.exists(cover_path): os.remove(cover_path)
req = urllib.request.Request(BASE + "/api/games/cover",
                             data=build_multipart("Hollow Knight", make_png_bytes((200, 60, 60))),
                             headers={"Content-Type": f"multipart/form-data; boundary={MP_BOUNDARY}"},
                             method="POST")
d = json.loads(urllib.request.urlopen(req, timeout=15).read())
ok("T-A1 封面上传返回 ok+cover_t", d.get("ok") is True and d.get("cover_t", 0) > 0, str(d))
ok("T-A2 cover.jpg 已写入游戏文件夹", os.path.exists(cover_path))
games = {g["name"]: g for g in get("/api/games")["games"]}
ok("T-A3 /api/games cover_t 已更新", games.get("Hollow Knight", {}).get("cover_t", 0) > 0)
try:
    req = urllib.request.Request(BASE + "/api/games/cover",
                                 data=build_multipart("Hollow Knight", b"not-an-image"),
                                 headers={"Content-Type": f"multipart/form-data; boundary={MP_BOUNDARY}"},
                                 method="POST")
    urllib.request.urlopen(req, timeout=15)
    ok("T-A4 无效图片被拒绝", False)
except urllib.error.HTTPError as e:
    ok("T-A4 无效图片被拒绝", e.code == 400, f"code={e.code}")

# ── T-B 重命名 ──────────────────────────────
out("== T-B 重命名 ==")
old_dir = os.path.join(SAMPLE, "Hollow Knight")
new_dir = os.path.join(SAMPLE, "Hollow Knight 2")
d = post("/api/games/rename", {"old_name": "Hollow Knight", "new_name": "Hollow Knight 2"})
ok("T-B1 重命名接口 ok", d.get("ok") is True, str(d))
ok("T-B2 磁盘文件夹已改名", os.path.exists(new_dir) and not os.path.exists(old_dir))
ok("T-B3 cover.jpg 跟随移动", os.path.exists(os.path.join(new_dir, "cover.jpg")))
games = {g["name"] for g in get("/api/games")["games"]}
ok("T-B4 数据库 game 已更新", "Hollow Knight 2" in games and "Hollow Knight" not in games)
games = {g["name"]: g for g in get("/api/games")["games"]}
ok("T-B5 截图索引跟随移动", games.get("Hollow Knight 2", {}).get("count") == 5)
d = post("/api/games/rename", {"old_name": "Hollow Knight 2", "new_name": "Cyberpunk 2077"})
ok("T-B6 重名被拒绝", d.get("ok") is not True, str(d))
d = post("/api/games/rename", {"old_name": "Hollow Knight 2", "new_name": 'bad:name*?'})
ok("T-B7 非法字符被拒绝", d.get("ok") is not True, str(d))
d = post("/api/games/rename", {"old_name": "Hollow Knight 2", "new_name": "Hollow Knight"})
ok("T-B8 改回原名", d.get("ok") is True and os.path.exists(old_dir))

# ── T-C 软删除（仅移除 + 忽略名单）──────────────────
out("== T-C 软删除 ==")
d = post("/api/games/delete", {"name": "Cyberpunk 2077", "delete_files": False})
ok("T-C1 软删除 ok", d.get("ok") is True and "忽略名单" in d.get("note", ""), str(d))
ok("T-C2 文件夹保留", os.path.exists(os.path.join(SAMPLE, "Cyberpunk 2077")))
games = {g["name"] for g in get("/api/games")["games"]}
ok("T-C3 游戏已从画廊移除", "Cyberpunk 2077" not in games)
cfg = json.loads(open(os.path.join(DATA, "config.json"), encoding="utf-8").read())
ok("T-C4 忽略名单已记录", "Cyberpunk 2077" in cfg.get("ignored_games", []))
post("/api/scan", {})
for _ in range(40):
    time.sleep(0.5)
    if not get("/api/scan/status")["running"]:
        break
games = {g["name"] for g in get("/api/games")["games"]}
ok("T-C5 重新扫描不会扫入", "Cyberpunk 2077" not in games)

# ── T-D 硬删除（回收站）────────────────────────
out("== T-D 硬删除 ==")
tmp_dir = os.path.join(SAMPLE, "TempGame")
os.makedirs(tmp_dir, exist_ok=True)
for i in range(2):
    with open(os.path.join(tmp_dir, f"t{i}.png"), "wb") as f:
        f.write(make_png_bytes((90, 90, 200)))
post("/api/scan", {})
for _ in range(40):
    time.sleep(0.5)
    if not get("/api/scan/status")["running"]:
        break
d = post("/api/games/delete", {"name": "TempGame", "delete_files": True})
ok("T-D0 未带二次确认被拒绝", d.get("error") is not None and "确认" in d.get("error", ""), str(d))
d = post("/api/games/delete", {"name": "TempGame", "delete_files": True, "confirmed": True})
ok("T-D1 硬删除 ok", d.get("ok") is True, str(d))
ok("T-D2 本地文件夹已移除", not os.path.exists(tmp_dir))
games = {g["name"] for g in get("/api/games")["games"]}
ok("T-D3 索引同步清理", "TempGame" not in games)

# ── T-E 打开文件夹 ──────────────────────────────
d = post("/api/games/open-folder", {"name": "Hollow Knight"})
ok("T-E 打开所在文件夹", d.get("ok") is True)

# ── 收尾：恢复样例库 ──────────────────────────
cover_path = os.path.join(SAMPLE, "Hollow Knight", "cover.jpg")
if os.path.exists(cover_path): os.remove(cover_path)
cfg = json.loads(open(os.path.join(DATA, "config.json"), encoding="utf-8").read())
cfg["ignored_games"] = []
with open(os.path.join(DATA, "config.json"), "w", encoding="utf-8") as f:
    json.dump(cfg, f, ensure_ascii=False, indent=2)
post("/api/scan", {})
for _ in range(40):
    time.sleep(0.5)
    if not get("/api/scan/status")["running"]:
        break

out(f"SUMMARY {len([r for _, r in results if r])}/{len(results)}")
subprocess.run(["taskkill", "/IM", "game-shot-gallery.exe", "/F"], capture_output=True)
LOG.close()
if any(not r for _, r in results):
    sys.exit(1)
