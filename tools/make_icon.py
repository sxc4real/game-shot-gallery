# -*- coding: utf-8 -*-
"""生成 1024x1024 应用图标底图（与 static/favicon.svg 同风格）→ 供 tauri icon 使用"""
from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "desktop" / "src-tauri" / "icons_src"
OUT.mkdir(parents=True, exist_ok=True)

S = 1024
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(img)

# 深色底（圆角方块）
BG = (14, 15, 19, 255)
d.rounded_rectangle([0, 0, S - 1, S - 1], radius=180, fill=BG)

# 海蓝取景框
ACCENT = (92, 168, 220, 255)
m, top, bot = 170, 224, 800   # 框: x=m..S-m, y=top..bot
lw = 44
d.rounded_rectangle([m, top, S - m, bot], radius=48, outline=ACCENT, width=lw)

# 中心镜头圆
cx, cy, r = S // 2, (top + bot) // 2, 168
d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=ACCENT)
# 内部深色瞳
r2 = 96
d.ellipse([cx - r2, cy - r2, cx + r2, cy + r2], fill=BG)
# 高光点
d.ellipse([cx + 14, cy - 60, cx + 74, cy], fill=(233, 231, 226, 255))

out = OUT / "icon.png"
img.save(out)
print(f"[√] {out}")
