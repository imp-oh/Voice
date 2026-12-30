# -*- coding: utf-8 -*-
"""Convert Tela-generated character action clips (pure magenta #FF00FF background)
into 16-frame transparent RGBA loops packed losslessly for `include_bytes!` in the app.

Usage: python scripts/build_mascot_anims.py [clips_dir] [out.bin]
Input clips: idle, blink, listen, focused, speak, paused, think, confused,
happy, cheer, wink, sleepy, doze, adjust, surprised, shy (.mp4).
Output order matches MascotMood (16 states) in the app.
All clips share one crop box and scale so the character stays the same size across moods.

Output: raw 144x144 RGBA frames are reconstructed bit-for-bit at startup from two zlib
streams (RGB temporal deltas + raw alpha); no visible change vs the old .rgba blob.
"""
import os
import struct
import subprocess
import sys
import zlib
from PIL import Image
import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_DIR = os.path.join(ROOT, "tmp", "tela")
DEFAULT_OUT = os.path.join(ROOT, "app", "mascot_anims_144.bin")
SIZE = 144
INNER = SIZE - 8
FRAMES_PER_MOOD = 16
CLIPS = [
    ("Idle", "idle.mp4"),
    ("Blink", "blink.mp4"),
    ("Listening", "listen.mp4"),
    ("ListeningFocused", "focused.mp4"),
    ("Speaking", "speak.mp4"),
    ("Paused", "paused.mp4"),
    ("Thinking", "think.mp4"),
    ("Confused", "confused.mp4"),
    ("Happy", "happy.mp4"),
    ("Cheer", "cheer.mp4"),
    ("Wink", "wink.mp4"),
    ("Sleepy", "sleepy.mp4"),
    ("Dozing", "doze.mp4"),
    ("Adjusting", "adjust.mp4"),
    ("Surprised", "surprised.mp4"),
    ("Shy", "shy.mp4"),
]


def decode(path: str) -> np.ndarray:
    probe = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
         "stream=width,height", "-of", "csv=p=0", path],
        capture_output=True, text=True, check=True,
    )
    w, h = [int(v) for v in probe.stdout.strip().split(",")[:2]]
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
        capture_output=True, check=True,
    ).stdout
    return np.frombuffer(raw, np.uint8).reshape(-1, h, w, 3)


def key_color(frame: np.ndarray) -> np.ndarray:
    border = np.concatenate([
        frame[:4].reshape(-1, 3), frame[-4:].reshape(-1, 3),
        frame[:, :4].reshape(-1, 3), frame[:, -4:].reshape(-1, 3),
    ]).astype(np.float32)
    return np.median(border, axis=0)


def chroma_key(cell: np.ndarray, bg: np.ndarray) -> np.ndarray:
    r, g, b = cell[:, :, 0], cell[:, :, 1], cell[:, :, 2]
    score = np.minimum(r, b) - g
    alpha = np.clip((215.0 - score) / (215.0 - 38.0), 0.0, 1.0)
    alpha[alpha < 0.03] = 0.0
    a = np.maximum(alpha, 1e-3)[:, :, None]
    rgb = np.clip((cell - (1.0 - alpha[:, :, None]) * bg) / a, 0.0, 255.0)
    out = np.dstack([rgb, alpha * 255.0]).astype(np.float32)
    out[out[:, :, 3] <= 0.0, :3] = 0.0
    return out


def sample_indices(n: int, k: int) -> list[int]:
    return list(np.linspace(0, n - 1, k).round().astype(int))


def resize_premul(rgba: np.ndarray, w: int, h: int) -> np.ndarray:
    alpha = rgba[:, :, 3] / 255.0
    premul = np.dstack([rgba[:, :, :3] * alpha[:, :, None], alpha * 255.0])
    channels = []
    for c in range(4):
        ch = Image.fromarray(premul[:, :, c].astype(np.float32), "F").resize((w, h), Image.LANCZOS)
        channels.append(np.asarray(ch, dtype=np.float32))
    a = np.clip(channels[3], 0.0, 255.0) / 255.0
    denom = np.maximum(a, 1e-4)[:, :, None]
    rgb = np.clip(np.dstack(channels[:3]) / denom, 0.0, 255.0)
    out = np.dstack([rgb, a * 255.0])
    out[a < 0.02] = 0.0
    return out


def place_on_canvas(rgba: np.ndarray, w: int, h: int, size: int) -> np.ndarray:
    sm = np.clip(rgba, 0.0, 255.0).astype(np.uint8)
    im = Image.fromarray(sm, "RGBA").resize((w, h), Image.LANCZOS)
    canvas = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    canvas.alpha_composite(im, ((size - w) // 2, (size - h) // 2))
    return np.asarray(canvas, dtype=np.uint8)


def main():
    src_dir = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_DIR
    out = sys.argv[2] if len(sys.argv) > 2 else DEFAULT_OUT
    keyed = []
    union = None
    w = h = 0
    for label, filename in CLIPS:
        path = os.path.join(src_dir, filename)
        frames = decode(path)
        w, h = frames.shape[2], frames.shape[1]
        bg = key_color(frames[0])
        idx = sample_indices(len(frames), FRAMES_PER_MOOD)
        mood_frames = []
        for i in idx:
            rgba = chroma_key(frames[i].astype(np.float32), bg)
            alpha = rgba[:, :, 3]
            ys, xs = np.where(alpha > 20.0)
            box = (int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1)
            union = box if union is None else (
                min(union[0], box[0]), min(union[1], box[1]),
                max(union[2], box[2]), max(union[3], box[3]),
            )
            mood_frames.append(rgba)
        keyed.append((label, mood_frames, bg))
        print(f"{label}: {len(frames)} decoded, kept {len(mood_frames)} frames, bg={bg.round(1).tolist()}")

    pad = 4
    x0, y0, x1, y1 = union
    bw, bh = x1 - x0, y1 - y0
    side = min(min(w, h), max(bw, bh) + pad * 2)
    cx, cy = (x0 + x1) // 2, (y0 + y1) // 2
    cx0 = max(0, min(w - side, cx - side // 2))
    cy0 = max(0, min(h - side, cy - side // 2))
    crop = (cx0, cy0, cx0 + side, cy0 + side)
    print("shared crop", crop, "side", side)

    packed = []
    preview_rows = []
    for label, frames, _bg in keyed:
        row = []
        for rgba in frames:
            piece = rgba[crop[1]:crop[3], crop[0]:crop[2]]
            scaled = resize_premul(piece, INNER, INNER)
            canvas = place_on_canvas(scaled, INNER, INNER, SIZE)
            packed.append(canvas)
            row.append(canvas)
        preview_rows.append((label, row))

    frames = np.stack(packed, axis=0)
    rgb = frames[..., :3].copy()
    for m in range(len(CLIPS)):
        base = m * FRAMES_PER_MOOD
        for f in range(FRAMES_PER_MOOD - 1, 0, -1):
            rgb[base + f] = (rgb[base + f].astype(np.int16) - rgb[base + f - 1].astype(np.int16)).astype(np.uint8)
    alpha = frames[..., 3].copy()
    rgb_enc = zlib.compressobj(9, zlib.DEFLATED, 15, memLevel=8, strategy=zlib.Z_RLE)
    rgb_bytes = rgb_enc.compress(rgb.tobytes()) + rgb_enc.flush()
    alpha_enc = zlib.compressobj(9, zlib.DEFLATED, 15, memLevel=8, strategy=zlib.Z_FILTERED)
    alpha_bytes = alpha_enc.compress(alpha.tobytes()) + alpha_enc.flush()
    with open(out, "wb") as f:
        f.write(struct.pack("<4sII", b"VMA1", len(rgb_bytes), len(alpha_bytes)))
        f.write(rgb_bytes)
        f.write(alpha_bytes)

    prev_w, prev_h = SIZE * FRAMES_PER_MOOD, SIZE * len(preview_rows)
    prev = Image.new("RGBA", (prev_w, prev_h), (23, 25, 31, 255))
    for y in range(0, prev_h, 12):
        for x in range(0, prev_w, 12):
            if ((x // 12) + (y // 12)) % 2:
                prev.paste((34, 37, 45, 255), (x, y, min(x + 12, prev_w), min(y + 12, prev_h)))
    for r, (label, row) in enumerate(preview_rows):
        for i, fr in enumerate(row):
            prev.alpha_composite(Image.fromarray(fr, "RGBA"), (i * SIZE, r * SIZE))
    prev_path = os.path.join(ROOT, "tmp", "mascot_anims_preview.png")
    os.makedirs(os.path.dirname(prev_path), exist_ok=True)
    prev.convert("RGB").save(prev_path)
    print("wrote", out, os.path.getsize(out), "bytes; preview", prev_path)


if __name__ == "__main__":
    main()
