"""How far each text, icon and picture of today's page is from its place in Next's picture, and how alike it looks (#1622).
  python3 measure.py <side.mjs --out dir> [name] [--all]      needs pillow and numpy
Each item's pixels are looked for in Next's picture around the same place (below the title bar), so a shift, another size,
weight, letter spacing or colour shows as a number. Prints what is off by 1 CSS px or more, or unlike; --all prints the rest too."""
import json, sys
from pathlib import Path
import numpy as np
from PIL import Image

args = [a for a in sys.argv[1:] if a != "--all"]
every, out = "--all" in sys.argv, Path(args[0])
names = args[1:] or sorted(p.stem[6:] for p in out.glob("today-*.json"))
load = lambda p: np.asarray(Image.open(p).convert("RGB")).astype(np.float32)


def find(patch, area):
    """The best place for `patch` in `area` by squared difference (by FFT), and its mean difference there."""
    H, W = area.shape[:2]
    h, w = patch.shape[:2]
    score = np.zeros((H - h + 1, W - w + 1))
    for c in range(3):
        a, p = area[..., c], patch[..., c]
        cross = np.fft.irfft2(np.fft.rfft2(a) * np.conj(np.fft.rfft2(p, (H, W))), (H, W))[: H - h + 1, : W - w + 1]
        s = np.pad((a.astype(np.float64) ** 2).cumsum(0).cumsum(1), ((1, 0), (1, 0)))
        score += s[h:, w:] - s[:-h, w:] - s[h:, :-w] + s[:-h, :-w] - 2 * cross + (p**2).sum()
    y, x = np.unravel_index(score.argmin(), score.shape)
    return x, y, float(np.sqrt(max(score[y, x], 0) / (h * w * 3)))


for name in names:
    today, nxt = load(out / f"today-{name}.png"), load(out / f"next-{name}.png")
    info = json.loads((out / f"today-{name}.json").read_text())
    k, rows = info["scale"], []
    for i in info["items"]:
        x0, y0 = max(int(i["x"] * k), 0), max(int(i["y"] * k), 0)
        x1, y1 = int((i["x"] + i["w"]) * k) + 1, int((i["y"] + i["h"]) * k) + 1
        patch = today[y0:y1, x0:x1]
        if min(patch.shape[:2]) < 3:
            continue
        near = int(24 * k)
        ay, ax = max(y0 - near, 0), max(x0 - near, 0)
        area = nxt[ay : y1 + int(90 * k), ax : x1 + near]
        if area.shape[0] < patch.shape[0] or area.shape[1] < patch.shape[1]:
            continue
        fx, fy, off = find(patch, area)
        # against how much there is to see in it: a faint text that is missing must not pass
        rows.append((i, (ax + fx - x0) / k, (ay + fy - y0) / k, off / max(float(patch.std()), 4)))
    # an item's own shift: against its column's usual one (the title bar, a row Next has more)
    print(f"== {name}: {len(rows)} items")
    for i, dx, dy, unlike in rows:
        if every or abs(dx) >= 1 or unlike > 0.35:
            print(f"{'UNLIKE' if unlike > 0.35 else '      '} {unlike:4.2f}  dx {dx:+6.1f} dy {dy:+6.1f}  {i['kind']:7} {i['w']:5.0f}x{i['h']:<3.0f} {i['size']:>7} {i['weight']} ls {i['spacing']:<8} {i['text'][:34]!r:38} {i['at']}")
