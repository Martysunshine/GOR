#!/usr/bin/env python
"""Render a preview PNG of an exercise pack folder (hillshade, buildings, towers, poles, route, air path).

usage: preview_pack.py <pack-dir> <out.png> [pixels-per-sample]

Reads manifest.json / world.json / terrain/*.i16le directly (no network, no gor code). Needs numpy + pillow.
"""
import json
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw


def main():
    pack = Path(sys.argv[1])
    out = Path(sys.argv[2])
    scale = int(sys.argv[3]) if len(sys.argv) > 3 else 2
    man = json.loads((pack / "manifest.json").read_text(encoding="utf-8"))
    world = json.loads((pack / "world.json").read_text(encoding="utf-8"))
    spec = man["chunk_spec"]
    n = spec["cells_per_side"]
    cell = spec["cell_mm"] / 1000.0
    q = spec["z_quantum_mm"] / 1000.0
    cxs = [c["cx"] for c in man["chunks"]]
    cys = [c["cy"] for c in man["chunks"]]
    x0, y0 = min(cxs), min(cys)  # chunk indices may be negative; the frame origin is sample (0,0)
    ncx, ncy = max(cxs) - x0 + 1, max(cys) - y0 + 1
    W, H = ncx * n + 1, ncy * n + 1
    z = np.full((H, W), np.nan)
    for c in man["chunks"]:
        b = (pack / "terrain" / ("c%+05d_%+05d.i16le" % (c["cx"], c["cy"]))).read_bytes()
        a = np.array(struct.unpack("<%dh" % (len(b) // 2), b), dtype=float).reshape(n + 1, n + 1) * q
        r, k = (c["cy"] - y0) * n, (c["cx"] - x0) * n
        z[r : r + n + 1, k : k + n + 1] = a
    zmin, zmax = np.nanmin(z), np.nanmax(z)
    gy, gx = np.gradient(z, cell)
    # light from the north-west
    shade = np.clip(0.5 + 0.9 * (-gx * 0.7 + gy * 0.7) / np.sqrt(1 + gx * gx + gy * gy) * 3, 0, 1)
    t = (z - zmin) / max(zmax - zmin, 1)
    rgb = np.stack([0.55 + 0.35 * t, 0.70 + 0.1 * t - 0.2 * t * t, 0.45 + 0.2 * t], -1) * shade[..., None]
    img = Image.fromarray((np.clip(rgb, 0, 1) * 255).astype(np.uint8)[::-1]).resize((W * scale, H * scale), Image.BILINEAR)
    d = ImageDraw.Draw(img)

    def px(p):
        return ((p["x_mm"] / 1000.0 / cell - x0 * n) * scale, (H - 1 - (p["y_mm"] / 1000.0 / cell - y0 * n)) * scale)

    import math

    for e in world["entities"]:
        s = e["shape"]
        x, y = px(e["pos"])
        if e["id"].startswith(("bldg-",)) and s["type"] == "box":
            hl, hw = s["length_mm"] / 2000.0 / cell * scale, s["width_mm"] / 2000.0 / cell * scale
            a = math.radians(e["yaw_mdeg"] / 1000.0)
            ca, sa = math.cos(a), math.sin(a)
            pts = [(x + ca * dx + sa * dy, y - sa * dx + ca * dy) for dx, dy in ((-hl, -hw), (hl, -hw), (hl, hw), (-hl, hw))]
            d.polygon(pts, fill=(120, 110, 105) if e["kind"] == "depot" else (200, 160, 130))
        elif e["id"].startswith("sub-"):
            d.rectangle((x - 3, y - 3, x + 3, y + 3), fill=(180, 60, 200))
    for e in world["entities"]:
        x, y = px(e["pos"])
        if e["id"].startswith("pole-"):
            d.ellipse((x - 1, y - 1, x + 1, y + 1), fill=(60, 60, 200))
    for r in world["routes"]:
        d.line([px(v) for v in r["vertices"]], fill=(255, 230, 0), width=3)
    for ap in world["air_paths"]:
        d.line([px(wp["pos"]) for wp in ap["waypoints"]], fill=(0, 220, 255), width=2)
    for e in world["entities"]:
        if e["id"].startswith("tower-"):
            x, y = px(e["pos"])
            d.ellipse((x - 3, y - 3, x + 3, y + 3), fill=(230, 20, 20), outline=(255, 255, 255))
    for st in world["stops"]:
        pass
    d.text((6, 6), "%s  %.1f x %.1f km  relief %.0f-%.0f m  N up" % (man["exercise_id"], (W - 1) * cell / 1000, (H - 1) * cell / 1000, zmin, zmax), fill=(0, 0, 0))
    img.save(out)
    print(out, img.size)


main()
