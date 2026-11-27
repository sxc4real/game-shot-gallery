# -*- coding: utf-8 -*-
"""生成 G2 · 双段折叠色 1024x1024 主图与 Tauri 全套图标（与 static/favicon.svg 1:1 一致）"""
from pathlib import Path
from PIL import Image, ImageChops, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
ICONS_SRC = ROOT / "desktop" / "src-tauri" / "icons_src"
ICONS_DIR = ROOT / "desktop" / "src-tauri" / "icons"
ICONS_SRC.mkdir(parents=True, exist_ok=True)
ICONS_DIR.mkdir(parents=True, exist_ok=True)

# 4x 超采样绘制后 LANCZOS 下采样，保证圆角、斜切与内描边边缘绝对平滑
SS = 4096
K = SS / 128.0


def p(v):
    return round(v * K)


def linear_grad_diag(size, c1, c2):
    """生成左上 (0,0) -> 右下 (size,size) 线性渐变 RGBA 图"""
    # 先沿水平方向生成 1D 渐变，再旋转 -45° 铺满 size×size，速度极快
    span = int(size * 1.6)
    strip = Image.new("RGBA", (span, 1))
    px = strip.load()
    for x in range(span):
        # 中心段 [0.18*span .. 0.82*span] 对应主框从左上到右下
        t = (x - 0.18 * span) / (0.64 * span)
        t = 0.0 if t < 0.0 else (1.0 if t > 1.0 else t)
        px[x, 0] = tuple(int(c1[i] + (c2[i] - c1[i]) * t) for i in range(4))
    band = strip.resize((span, span), Image.Resampling.BILINEAR).rotate(-45, resample=Image.Resampling.BICUBIC)
    off = (band.width - size) // 2
    return band.crop((off, off, off + size, off + size))


def make_master():
    canvas = Image.new("RGBA", (SS, SS), (0, 0, 0, 0))

    # 1. 圆角黑曜底板 (x=4..124, y=4..124, rx=28)
    bg_mask = Image.new("L", (SS, SS), 0)
    ImageDraw.Draw(bg_mask).rounded_rectangle([p(4), p(4), p(124), p(124)], radius=p(28), fill=255)
    bg_grad = linear_grad_diag(SS, (18, 22, 35, 255), (6, 7, 12, 255))
    canvas.paste(bg_grad, (0, 0), bg_mask)

    # 1px (2/128) 半透明白色玻璃内描边
    rim = Image.new("RGBA", (SS, SS), (0, 0, 0, 0))
    ImageDraw.Draw(rim).rounded_rectangle(
        [p(4), p(4), p(124), p(124)],
        radius=p(28),
        outline=(255, 255, 255, 36),
        width=p(2),
    )
    canvas = Image.alpha_composite(canvas, rim)

    # 2. 外圈公共圆角方框骨架：外 [24,26..104,102] r=14，内空 [40,42..88,86] r=4
    outer = Image.new("L", (SS, SS), 0)
    ImageDraw.Draw(outer).rounded_rectangle([p(24), p(26), p(104), p(102)], radius=p(14), fill=255)
    inner = Image.new("L", (SS, SS), 0)
    ImageDraw.Draw(inner).rounded_rectangle([p(40), p(42), p(88), p(86)], radius=p(4), fill=255)
    ring = ImageChops.subtract(outer, inner)

    # 左上折框 top: 保留 x<=96 的顶边、左边、左半底边（斜切 (66,86)->(54,102)）
    top_clip = Image.new("L", (SS, SS), 0)
    td = ImageDraw.Draw(top_clip)
    td.polygon(
        [
            (0, 0),
            (p(96), 0),
            (p(96), p(42)),
            (p(40), p(42)),
            (p(40), p(86)),
            (p(66), p(86)),
            (p(54), p(102)),
            (p(54), SS),
            (0, SS),
        ],
        fill=255,
    )
    top_mask = ImageChops.multiply(ring, top_clip)
    top_grad = linear_grad_diag(SS, (224, 242, 254, 255), (56, 189, 248, 255))
    canvas.paste(top_grad, (0, 0), top_mask)

    # 右下折臂 bot: 保留右下弧臂 + 横向指针 (62,55..104,69)
    bot_clip = Image.new("L", (SS, SS), 0)
    bd = ImageDraw.Draw(bot_clip)
    bd.polygon(
        [
            (p(88), p(55)),
            (SS, p(55)),
            (SS, SS),
            (p(54), SS),
            (p(54), p(102)),
            (p(66), p(86)),
            (p(88), p(86)),
        ],
        fill=255,
    )
    bot_mask = ImageChops.multiply(ring, bot_clip)
    ImageDraw.Draw(bot_mask).rectangle([p(62), p(55), p(89), p(69)], fill=255)
    bot_grad = linear_grad_diag(SS, (59, 130, 246, 255), (124, 58, 237, 255))
    canvas.paste(bot_grad, (0, 0), bot_mask)

    # 3. 中心焦点圆 (54, 62, r=5.5)
    dot_mask = Image.new("L", (SS, SS), 0)
    ImageDraw.Draw(dot_mask).ellipse([p(54 - 5.5), p(62 - 5.5), p(54 + 5.5), p(62 + 5.5)], fill=255)
    dot_fill = Image.new("RGBA", (SS, SS), (224, 242, 254, 255))
    canvas.paste(dot_fill, (0, 0), dot_mask)

    return canvas.resize((1024, 1024), Image.Resampling.LANCZOS)


def main():
    master = make_master()
    src_out = ICONS_SRC / "icon.png"
    master.save(src_out)
    print(f"[√] {src_out}")

    png_sizes = {
        "32x32.png": 32,
        "64x64.png": 64,
        "128x128.png": 128,
        "128x128@2x.png": 256,
        "icon.png": 512,
        "Square30x30Logo.png": 30,
        "Square44x44Logo.png": 44,
        "StoreLogo.png": 50,
        "Square71x71Logo.png": 71,
        "Square89x89Logo.png": 89,
        "Square107x107Logo.png": 107,
        "Square142x142Logo.png": 142,
        "Square150x150Logo.png": 150,
        "Square284x284Logo.png": 284,
        "Square310x310Logo.png": 310,
    }
    for name, sz in png_sizes.items():
        master.resize((sz, sz), Image.Resampling.LANCZOS).save(ICONS_DIR / name)

    ico_out = ICONS_DIR / "icon.ico"
    master.save(
        ico_out,
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (256, 256)],
    )
    print(f"[√] {ico_out} + {len(png_sizes)} PNGs updated")


if __name__ == "__main__":
    main()
