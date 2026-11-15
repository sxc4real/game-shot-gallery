# -*- coding: utf-8 -*-
"""生成假截图样例到 _sample_shots/（仅测试用，下划线前缀目录可随时删）。"""
import os
import random
from datetime import datetime, timedelta
from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "_sample_shots"

GAMES = {
    "Cyberpunk 2077": (6, (255, 170, 40), (45, 15, 70)),
    "塞尔达传说 王国之泪": (8, (110, 220, 160), (18, 60, 48)),
    "Hollow Knight": (5, (150, 185, 255), (16, 20, 38)),
}

random.seed(20261114)
base = datetime(2026, 11, 1, 20, 0, 0)
n = 0
for game, (count, c1, c2) in GAMES.items():
    gdir = OUT / game
    gdir.mkdir(parents=True, exist_ok=True)
    for k in range(count):
        n += 1
        w, h = random.choice([(1920, 1080), (2560, 1440), (1920, 1080)])
        mask = Image.linear_gradient("L").resize((w, h))
        img = Image.composite(Image.new("RGB", (w, h), c1), Image.new("RGB", (w, h), c2), mask)
        d = ImageDraw.Draw(img)
        for _ in range(7):
            x, y = random.randint(0, w), random.randint(0, h)
            r = random.randint(40, 260)
            col = tuple(max(0, min(255, c + random.randint(-70, 70))) for c in c1)
            d.ellipse([x - r, y - r, x + r, y + r], outline=col, width=3)
        ts = base + timedelta(hours=n * 9, minutes=random.randint(0, 55))
        d.text((60, 60), f"{game}  #{k + 1}", fill=(255, 255, 255))
        d.text((60, 100), f"{w}x{h}   {ts:%Y-%m-%d %H:%M}", fill=(225, 225, 225))
        p = gdir / f"shot_{k + 1:02d}.png"
        img.save(p, "PNG")
        stamp = ts.timestamp()
        os.utime(p, (stamp, stamp))
        print(f"[√] {p.name:20s} {ts:%Y-%m-%d %H:%M}  {w}x{h}")

print(f"\n共生成 {n} 张 → {OUT}")
