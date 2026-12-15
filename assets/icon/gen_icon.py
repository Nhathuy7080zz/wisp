"""Renders wisp's icons (app, tray, tray-paused) and writes the .ico files next to this script.

Each size is drawn on its own (16x supersampled, then reduced) instead of shrinking one big
bitmap, so the small tray sizes stay sharp. Requires Pillow: `python gen_icon.py`.
"""

import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
SS = 16  # supersampling factor

ACCENT_TOP = (165, 243, 252)  # pale cyan tip
ACCENT_BOTTOM = (14, 165, 233)  # sky-500 base, around theme accent #38BDF8
CORE = (240, 253, 255)
PAUSED_TOP = (203, 213, 225)
PAUSED_BOTTOM = (100, 116, 139)
TILE_TOP = (30, 41, 59)
TILE_BOTTOM = (11, 17, 32)


def flame(size, box, lean=0.30, steps=240):
    """Points of a leaning teardrop ("wisp") inside `box` = (x0, y0, x1, y1) in pixels."""
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    pts = []
    for i in range(steps):
        t = 2 * math.pi * i / steps
        u = 0.5 + 0.5 * math.sin(t) * math.sin(t / 2) ** 2.4  # 0..1 across, pointed top
        v = (1 - math.cos(t)) / 2  # 0 at the tip, 1 at the bottom
        u += lean * (1 - v) ** 2.6 - lean * 0.18  # tip curls right like a drifting flame
        pts.append((x0 + u * w, y0 + v * h))
    return pts


def vertical_gradient(size, top, bottom):
    grad = Image.new("RGBA", (1, size))
    for y in range(size):
        k = y / max(size - 1, 1)
        grad.putpixel((0, y), tuple(round(a + (b - a) * k) for a, b in zip(top, bottom)) + (255,))
    return grad.resize((size, size))


def glyph_layer(n, top, bottom, core_alpha, glow, pad_ratio=0.08):
    """The flame drawn at `n` px (already supersampled)."""
    pad = n * pad_ratio
    box = (pad + n * 0.04, pad, n - pad - n * 0.04, n - pad)
    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).polygon(flame(n, box), fill=255)
    layer = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    layer.paste(vertical_gradient(n, top, bottom), (0, 0), mask)
    if core_alpha:
        cx0, cx1 = n * 0.36, n * 0.60
        core_box = (cx0, n * 0.46, cx1, n * 0.86)
        core = Image.new("L", (n, n), 0)
        ImageDraw.Draw(core).polygon(flame(n, core_box, lean=0.22), fill=core_alpha)
        core = core.filter(ImageFilter.GaussianBlur(n * 0.02))
        layer.paste(Image.new("RGBA", (n, n), CORE + (255,)), (0, 0), core)
    if glow:
        halo = mask.filter(ImageFilter.GaussianBlur(n * 0.06)).point(lambda a: a * glow // 255)
        under = Image.new("RGBA", (n, n), bottom + (0,))
        under.putalpha(halo)
        layer = Image.alpha_composite(under, layer)
    return layer


def render(size, kind):
    n = size * SS
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    if kind == "app":
        tile = Image.new("L", (n, n), 0)
        r = n * 0.22
        ImageDraw.Draw(tile).rounded_rectangle((0, 0, n - 1, n - 1), radius=r, fill=255)
        img.paste(vertical_gradient(n, TILE_TOP, TILE_BOTTOM), (0, 0), tile)
        if size >= 32:
            ImageDraw.Draw(img).rounded_rectangle(
                (SS // 2, SS // 2, n - 1 - SS // 2, n - 1 - SS // 2),
                radius=r, outline=(255, 255, 255, 22), width=SS,
            )
        inner = int(n * (0.82 if size <= 24 else 0.70))
        g = glyph_layer(inner, ACCENT_TOP, ACCENT_BOTTOM, 230, 120 if size >= 32 else 0)
        off = (n - inner) // 2
        img.alpha_composite(g, (off, off))
    elif kind == "tray":
        img = glyph_layer(n, ACCENT_TOP, ACCENT_BOTTOM, 230, 0, pad_ratio=0.02)
    else:  # tray-paused: same glyph, greyed and dimmed
        img = glyph_layer(n, PAUSED_TOP, PAUSED_BOTTOM, 0, 0, pad_ratio=0.02)
        img.putalpha(img.getchannel("A").point(lambda a: a * 170 // 255))
    return img.resize((size, size), Image.LANCZOS)


def write_ico(name, kind, sizes):
    images = [render(s, kind) for s in sizes]
    images[-1].save(HERE / name, format="ICO", sizes=[(s, s) for s in sizes],
                    append_images=images[:-1])
    return images


if __name__ == "__main__":
    app = write_ico("wisp.ico", "app", [16, 24, 32, 48, 64, 128, 256])
    write_ico("wisp-tray.ico", "tray", [16, 20, 24, 32, 40, 48, 64])
    write_ico("wisp-tray-paused.ico", "paused", [16, 20, 24, 32, 40, 48, 64])
    print("wrote", ", ".join(p.name for p in sorted(HERE.glob("*.ico"))))
