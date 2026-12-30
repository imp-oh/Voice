# -*- coding: utf-8 -*-
"""Build the Voice application icon from the animated mascot's character sheet.

Takes the top-left idle cell of `app/mascot_sheet.png` (orange twin-tail cat-girl with
dark headphones, magenta #FF00FF background), chroma-keys it, crops the head/shoulders
and composes a dark rounded-square icon with a warm glow.

Outputs:
  app/icon.png       256x256 PNG
  app/icon.ico       multi-size Windows icon (16..256)
  app/icon_256.rgba  raw RGBA for the egui window icon
  docs/icon.png      README icon copy
  tmp/icon_preview.png  small-size legibility preview
"""
import os
import sys
from PIL import Image, ImageDraw, ImageFilter
import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SRC = os.path.join(ROOT, "app", "mascot_sheet.png")
CROP = (92, 8, 540, 456)
CANVAS = 512
SCALE = 0.92


def chroma_key(cell: np.ndarray) -> np.ndarray:
    border = np.concatenate([
        cell[:4].reshape(-1, 3), cell[-4:].reshape(-1, 3),
        cell[:, :4].reshape(-1, 3), cell[:, -4:].reshape(-1, 3),
    ]).astype(np.float32)
    bg = np.median(border, axis=0)
    r, g, b = cell[:, :, 0], cell[:, :, 1], cell[:, :, 2]
    score = np.minimum(r, b) - g
    alpha = np.clip((215.0 - score) / (215.0 - 38.0), 0.0, 1.0)
    alpha[alpha < 0.03] = 0.0
    a = np.maximum(alpha, 1e-3)[:, :, None]
    rgb = np.clip((cell - (1.0 - alpha[:, :, None]) * bg) / a, 0, 255)
    out = np.dstack([rgb, alpha * 255.0]).astype(np.uint8)
    out[out[:, :, 3] == 0, :3] = 0
    return out


def rounded_background() -> Image.Image:
    s = CANVAS
    grad = Image.new("RGB", (s, s))
    px = grad.load()
    for y in range(s):
        t = y / (s - 1)
        r = int(30 * (1 - t) + 12 * t)
        g = int(34 * (1 - t) + 14 * t)
        b = int(45 * (1 - t) + 20 * t)
        for x in range(s):
            px[x, y] = (r, g, b)
    glow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(glow).ellipse((70, 30, s - 70, s - 110), fill=(255, 159, 10, 95))
    glow = glow.filter(ImageFilter.GaussianBlur(100))
    base = Image.alpha_composite(grad.convert("RGBA"), glow)
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle((8, 8, s - 8, s - 8), radius=112, fill=255)
    out = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    out.paste(base, (0, 0), mask)
    ImageDraw.Draw(out).rounded_rectangle((8, 8, s - 8, s - 8), radius=112, outline=(255, 159, 10, 120), width=3)
    return out


def build_master() -> Image.Image:
    sheet = Image.open(SRC).convert("RGB")
    w, h = sheet.size
    cell = sheet.crop((0, 0, w // 2, h // 2))
    arr = np.asarray(cell).astype(np.float32)
    char = Image.fromarray(chroma_key(arr), "RGBA")
    piece = char.crop(CROP)
    box = CANVAS * SCALE
    k = box / max(piece.size)
    nw, nh = round(piece.width * k), round(piece.height * k)
    piece = piece.resize((nw, nh), Image.LANCZOS)
    icon = rounded_background()
    icon.alpha_composite(piece, ((CANVAS - nw) // 2, (CANVAS - nh) // 2))
    return icon


def main():
    master = build_master()
    icon256 = master.resize((256, 256), Image.LANCZOS)
    app_dir = os.path.join(ROOT, "app")
    docs_dir = os.path.join(ROOT, "docs")
    icon256.save(os.path.join(app_dir, "icon.png"), "PNG", optimize=True)
    icon256.save(os.path.join(docs_dir, "icon.png"), "PNG", optimize=True)
    with open(os.path.join(app_dir, "icon_256.rgba"), "wb") as f:
        f.write(icon256.tobytes())
    sizes = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
    master.save(os.path.join(app_dir, "icon.ico"), format="ICO", sizes=sizes)
    # small-size legibility preview on light + dark strips
    prev = Image.new("RGB", (440, 180), (245, 245, 247))
    x = 10
    for sz in (128, 64, 48, 32, 24, 16):
        im = master.resize((sz, sz), Image.LANCZOS)
        for j, bgcol in enumerate(((245, 245, 247), (24, 26, 32))):
            tile = Image.new("RGB", (sz, sz), bgcol)
            tile.paste(im, (0, 0), im)
            prev.paste(tile, (x, 12 + j * 84))
        x += sz + 10
    prev_path = os.path.join(ROOT, "tmp", "icon_preview.png")
    os.makedirs(os.path.dirname(prev_path), exist_ok=True)
    prev.save(prev_path)
    print("wrote", os.path.join(app_dir, "icon.png"), os.path.getsize(os.path.join(app_dir, "icon.png")), "bytes")
    print("wrote", os.path.join(app_dir, "icon.ico"), os.path.getsize(os.path.join(app_dir, "icon.ico")), "bytes")
    print("preview", prev_path)


if __name__ == "__main__":
    main()
