#!/usr/bin/env python3
"""Рисует иконку JView и раскладывает её по проекту.

Знак: фигурные скобки JSON с «узлами дерева» (три точки) между ними
на синем фоне со скруглёнными углами.

    pip install cairocffi pillow
    python3 tools/make_icons.py            # из корня репозитория
"""
import io
import os
import sys

import cairocffi as cairo
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOP = (0x4A / 255, 0x8B / 255, 0xEA / 255)
BOTTOM = (0x1D / 255, 0x4F / 255, 0xA8 / 255)
DOT = (0xFF / 255, 0xA6 / 255, 0x3D / 255)
WHITE = (1, 1, 1)


def brace_path(ctx, cx, y0, y1, w, arm, mirror):
    """Фигурная скобка '{' (или '}' при mirror) в единичных координатах."""
    s = -1 if mirror else 1
    ym = (y0 + y1) / 2
    r = 0.08
    ctx.move_to(cx + s * arm, y0)
    ctx.curve_to(cx, y0, cx, y0, cx, y0 + r)
    ctx.line_to(cx, ym - 0.06)
    ctx.curve_to(cx, ym - 0.015, cx - s * w * 0.4, ym, cx - s * w, ym)
    ctx.curve_to(cx - s * w * 0.4, ym, cx, ym + 0.015, cx, ym + 0.06)
    ctx.line_to(cx, y1 - r)
    ctx.curve_to(cx, y1, cx, y1, cx + s * arm, y1)


def draw_glyph(ctx, px, color=WHITE, dot=DOT):
    """Скобки и точки в единичном квадрате; px — размер в пикселях (для мелких размеров линии толще)."""
    lw = max(0.066, 1.7 / px)
    ctx.set_line_width(lw)
    ctx.set_line_cap(cairo.LINE_CAP_ROUND)
    ctx.set_line_join(cairo.LINE_JOIN_ROUND)
    ctx.set_source_rgb(*color)
    brace_path(ctx, 0.31, 0.25, 0.75, 0.07, 0.065, False)
    ctx.stroke()
    brace_path(ctx, 0.69, 0.25, 0.75, 0.07, 0.065, True)
    ctx.stroke()
    rad = max(0.043, 1.25 / px)
    ctx.set_source_rgb(*dot)
    for y in (0.375, 0.5, 0.625):
        ctx.arc(0.5, y, rad, 0, 6.2832)
        ctx.fill()


def rounded_rect(ctx, x, y, w, h, r):
    ctx.new_sub_path()
    ctx.arc(x + w - r, y + r, r, -1.5708, 0)
    ctx.arc(x + w - r, y + h - r, r, 0, 1.5708)
    ctx.arc(x + r, y + h - r, r, 1.5708, 3.1416)
    ctx.arc(x + r, y + r, r, 3.1416, 4.7124)
    ctx.close_path()


def gradient():
    g = cairo.LinearGradient(0, 0, 0, 1)
    g.add_color_stop_rgb(0, *TOP)
    g.add_color_stop_rgb(1, *BOTTOM)
    return g


def render(px, kind, margin=0.0):
    """kind: full — иконка целиком; bg — только фон; fg — только знак (для адаптивной иконки)."""
    surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, px, px)
    ctx = cairo.Context(surf)
    ctx.scale(px, px)
    if kind == "full":
        m = margin
        rounded_rect(ctx, m, m, 1 - 2 * m, 1 - 2 * m, 0.225 * (1 - 2 * m))
        ctx.set_source(gradient())
        ctx.fill()
        ctx.translate(m, m)
        ctx.scale(1 - 2 * m, 1 - 2 * m)
        draw_glyph(ctx, px * (1 - 2 * m))
    elif kind == "bg":
        ctx.rectangle(0, 0, 1, 1)
        ctx.set_source(gradient())
        ctx.fill()
    elif kind == "fg":
        # знак в «безопасной зоне» адаптивной иконки
        k = 0.76
        ctx.translate((1 - k) / 2, (1 - k) / 2)
        ctx.scale(k, k)
        draw_glyph(ctx, px * k)
    buf = io.BytesIO()
    surf.write_to_png(buf)
    buf.seek(0)
    return Image.open(buf).convert("RGBA")


def vector_mono():
    """Монохромный вариант (Android 13+, «тематические» иконки) — VectorDrawable 108×108."""
    k, off, S = 0.76, 0.12, 108.0

    def P(x, y):
        return f"{(off + x * k) * S:.2f},{(off + y * k) * S:.2f}"

    def brace(cx, mirror):
        s = -1 if mirror else 1
        y0, y1, w, arm, r = 0.25, 0.75, 0.07, 0.065, 0.08
        ym = 0.5
        return (
            f"M{P(cx + s * arm, y0)} C{P(cx, y0)} {P(cx, y0)} {P(cx, y0 + r)} L{P(cx, ym - 0.06)} "
            f"C{P(cx, ym - 0.015)} {P(cx - s * w * 0.4, ym)} {P(cx - s * w, ym)} "
            f"C{P(cx - s * w * 0.4, ym)} {P(cx, ym + 0.015)} {P(cx, ym + 0.06)} "
            f"L{P(cx, 0.75 - r)} C{P(cx, y1)} {P(cx, y1)} {P(cx + s * arm, y1)}"
        )

    rad = 0.043 * k * S
    dots = "".join(
        f"M{(off + 0.5 * k) * S - rad:.2f},{(off + y * k) * S:.2f} a{rad:.2f},{rad:.2f} 0 1,0 {2 * rad:.2f},0 a{rad:.2f},{rad:.2f} 0 1,0 {-2 * rad:.2f},0 "
        for y in (0.375, 0.5, 0.625)
    )
    sw = 0.066 * k * S
    return f"""<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp" android:height="108dp" android:viewportWidth="108" android:viewportHeight="108">
    <path android:strokeColor="#FFFFFFFF" android:strokeWidth="{sw:.2f}" android:strokeLineCap="round" android:strokeLineJoin="round"
        android:pathData="{brace(0.31, False)}" />
    <path android:strokeColor="#FFFFFFFF" android:strokeWidth="{sw:.2f}" android:strokeLineCap="round" android:strokeLineJoin="round"
        android:pathData="{brace(0.69, True)}" />
    <path android:fillColor="#FFFFFFFF" android:pathData="{dots.strip()}" />
</vector>
"""


def make_macos():
    """macOS: .icns для JView.app. По правилам Apple знак занимает 824 из 1024
    точек (поля по 100), каждый размер нарисован отдельно."""
    out = os.path.join(ROOT, "macos", "assets")
    os.makedirs(out, exist_ok=True)
    margin = 100 / 1024
    big = render(1024, "full", margin=margin)
    big.save(os.path.join(out, "AppIcon.png"))
    sizes = [16, 32, 64, 128, 256, 512]
    big.save(os.path.join(out, "JView.icns"), format="ICNS",
             append_images=[render(s, "full", margin=margin) for s in sizes])


def main():
    # ---- Windows: .ico со всеми размерами, каждый нарисован отдельно ----
    sizes = [256, 128, 64, 48, 32, 24, 16]
    imgs = [render(s, "full") for s in sizes]
    ico = os.path.join(ROOT, "windows", "assets", "jview.ico")
    os.makedirs(os.path.dirname(ico), exist_ok=True)
    imgs[0].save(ico, format="ICO", sizes=[(s, s) for s in sizes], append_images=imgs[1:])

    # ---- Android ----
    res = os.path.join(ROOT, "android", "app", "src", "main", "res")
    dens = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}
    for d, f in dens.items():
        out = os.path.join(res, f"mipmap-{d}")
        os.makedirs(out, exist_ok=True)
        legacy = round(48 * f)
        layer = round(108 * f)
        render(legacy, "full", margin=0.06).save(os.path.join(out, "ic_launcher.png"))
        render(layer, "fg").save(os.path.join(out, "ic_launcher_foreground.png"))
        render(layer, "bg").save(os.path.join(out, "ic_launcher_background.png"))
    os.makedirs(os.path.join(res, "drawable"), exist_ok=True)
    with open(os.path.join(res, "drawable", "ic_launcher_monochrome.xml"), "w") as fh:
        fh.write(vector_mono())
    adaptive = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@mipmap/ic_launcher_background" />
    <foreground android:drawable="@mipmap/ic_launcher_foreground" />{mono}
</adaptive-icon>
"""
    for folder, mono in (("mipmap-anydpi-v26", ""), ("mipmap-anydpi-v33", '\n    <monochrome android:drawable="@drawable/ic_launcher_monochrome" />')):
        os.makedirs(os.path.join(res, folder), exist_ok=True)
        with open(os.path.join(res, folder, "ic_launcher.xml"), "w") as fh:
            fh.write(adaptive.format(mono=mono))

    make_macos()

    # ---- превью ----
    if len(sys.argv) > 1:
        prev = Image.new("RGBA", (900, 300), (245, 245, 245, 255))
        x = 20
        for s in (256, 128, 64, 48, 32, 24, 16):
            prev.alpha_composite(render(s, "full"), (x, 150 - s // 2))
            x += s + 20
        prev.save(sys.argv[1])
    print("иконки готовы")


if __name__ == "__main__":
    main()
