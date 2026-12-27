# -*- coding: utf-8 -*-
"""Convert the 2x2 chibi mascot sheet (magenta #FF00FF background) into four
transparent 192x192 RGBA frames packed for `include_bytes!` in the app.

Usage: python scripts/build_mascot_frames.py [sheet.png] [out.rgba] [out_sheet_copy.png]
Order: idle, blink, listen, speak (top-left, top-right, bottom-left, bottom-right).
"""
import os
import sys
from PIL import Image
import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_SRC = os.path.join(ROOT, "app", "mascot_sheet.png")
DEFAULT_OUT = os.path.join(ROOT, "app", "mascot_frames_192.rgba")
SIZE = 192
MAGENTA = np.array([253.0, 5.0, 253.0], dtype=np.float32)


def chroma_key(cell: np.ndarray) -> np.ndarray:
    r, g, b = cell[:, :, 0], cell[:, :, 1], cell[:, :, 2]
    score = np.minimum(r, b) - g
    alpha = np.clip((215.0 - score) / (215.0 - 38.0), 0.0, 1.0)
    a = np.maximum(alpha, 1e-3)[:, :, None]
    rgb = np.clip((cell - (1.0 - alpha[:, :, None]) * MAGENTA) / a, 0, 255)
    return np.dstack([rgb, alpha * 255.0]).astype(np.uint8)


def frame_from_cell(rgba: np.ndarray) -> Image.Image:
    alpha = rgba[:, :, 3]
    ys, xs = np.where(alpha > 20)
    pad = 4
    x0 = max(0, int(xs.min()) - pad)
    y0 = max(0, int(ys.min()) - pad)
    x1 = min(rgba.shape[1], int(xs.max()) + 1 + pad)
    y1 = min(rgba.shape[0], int(ys.max()) + 1 + pad)
    im = Image.fromarray(rgba[y0:y1, x0:x1], "RGBA")
    inner = SIZE - 8
    scale = inner / max(im.size)
    nw, nh = max(1, round(im.width * scale)), max(1, round(im.height * scale))
    im = im.resize((nw, nh), Image.LANCZOS)
    canvas = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    canvas.alpha_composite(im, ((SIZE - nw) // 2, (SIZE - nh) // 2))
    return canvas


def main():
    src = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_SRC
    out = sys.argv[2] if len(sys.argv) > 2 else DEFAULT_OUT
    copy_sheet = sys.argv[3] if len(sys.argv) > 3 else None
    im = Image.open(src).convert("RGB")
    arr = np.asarray(im).astype(np.float32)
    if copy_sheet and os.path.abspath(src) != os.path.abspath(copy_sheet):
        os.makedirs(os.path.dirname(copy_sheet), exist_ok=True)
        im.save(copy_sheet)
    h, w = arr.shape[:2]
    cw, ch = w // 2, h // 2
    cells = [arr[0:ch, 0:cw], arr[0:ch, cw:cw * 2], arr[ch:ch * 2, 0:cw], arr[ch:ch * 2, cw:cw * 2]]
    frames = [frame_from_cell(chroma_key(c)) for c in cells]
    with open(out, "wb") as f:
        for fr in frames:
            f.write(np.asarray(fr, dtype=np.uint8).tobytes())
    # previews for inspection
    prev = Image.new("RGBA", (SIZE * 4, SIZE), (23, 25, 31, 255))
    for i, fr in enumerate(frames):
        prev.alpha_composite(fr, (i * SIZE, 0))
    prev_path = os.path.join(os.path.dirname(out), "..", "tmp", "mascot_frames_preview.png")
    os.makedirs(os.path.dirname(prev_path), exist_ok=True)
    prev.convert("RGB").save(prev_path)
    print("wrote", out, os.path.getsize(out), "bytes; preview", prev_path)


if __name__ == "__main__":
    main()
