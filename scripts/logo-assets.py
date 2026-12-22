"""rhyper's logo files from one drawing.

  python scripts/logo-assets.py trace <drawing.png>   red logo on a light background -> ui/src/logo.svg
  python scripts/logo-assets.py                         ui/src/logo.svg -> every raster below

Rasters: ui/src/icon.png (256), ui/src-tauri/icons/icon.ico (16-256), ui/src-tauri/icons/tray.png (32),
scripts/firmware-logo.bmp (200x200, 24-bit, on black) and firmware-logo-50.bmp (50x50, 8-bit, on #e6e6e6);
firmware-logo.ps1 swaps the firmware's bitmaps byte for byte, so those two keep their size and header.
Needs Pillow, numpy and (for trace) scikit-image.
"""
import re, sys
from pathlib import Path
import numpy as np
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SVG = ROOT / "ui/src/logo.svg"
FILL = "#A3142D"
VIEW = 1000  # viewBox size; path coordinates are integers in it


def trace(src):
    from skimage.filters import gaussian
    from skimage.measure import approximate_polygon, find_contours
    from skimage.morphology import closing, disk, opening, remove_small_holes, remove_small_objects
    im = np.asarray(Image.open(src).convert("RGB")).astype(float)
    red = im[..., 0] - (im[..., 1] + im[..., 2]) / 2  # the gray background has none, the logo ~100
    m = gaussian(red, sigma=1.5, preserve_range=True) > 42
    m = closing(opening(m, disk(2)), disk(2))
    m = remove_small_holes(remove_small_objects(m, max_size=400), max_size=150)
    ys, xs = np.nonzero(m)
    side = max(np.ptp(xs), np.ptp(ys)) * 1.03  # a little room around the drawing
    cx, cy = (xs.min() + xs.max()) / 2, (ys.min() + ys.max()) / 2
    k = VIEW / side
    a = np.pad(gaussian(m.astype(float), sigma=1.2), 1)  # padded: contours at the border close
    paths = []
    for c in find_contours(a, 0.5):
        c = approximate_polygon(c, tolerance=0.7)
        pts = [(round((x - 1 - cx) * k + VIEW / 2), round((y - 1 - cy) * k + VIEW / 2)) for y, x in c]
        pts = [p for i, p in enumerate(pts) if i == 0 or p != pts[i - 1]]
        if len(pts) > 3:
            paths.append("M" + "L".join(f"{x} {y}" for x, y in pts) + "Z")
    SVG.write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {VIEW} {VIEW}">'
                   f'<path fill="{FILL}" fill-rule="evenodd" d="{"".join(paths)}"/></svg>\n', encoding="utf-8")
    print(f"{SVG}: {len(paths)} outlines, {SVG.stat().st_size} bytes")


def polygons():
    d = re.search(r' d="([^"]+)"', SVG.read_text(encoding="utf-8")).group(1)
    return [[tuple(map(float, p.split())) for p in s.split("L")] for s in re.findall(r"M([^Z]+)Z", d)]


def render(size, rgb=(0xA3, 0x14, 0x2D)):
    """RGBA at size x size: even-odd fill drawn 8x larger, then scaled down (anti-aliased)."""
    big = size * 8
    mask = Image.new("1", (big, big), 0)
    for poly in polygons():
        one = Image.new("1", (big, big), 0)
        ImageDraw.Draw(one).polygon([(x * big / VIEW, y * big / VIEW) for x, y in poly], fill=1)
        mask = Image.fromarray(np.asarray(mask) ^ np.asarray(one))  # even-odd: holes cancel
    alpha = mask.convert("L").resize((size, size), Image.LANCZOS)
    img = Image.new("RGBA", (size, size), rgb + (0,))
    img.putalpha(alpha)
    return img


def on(bg, img):
    out = Image.new("RGB", img.size, bg)
    out.paste(img, mask=img.getchannel("A"))
    return out


def rasters():
    ui = ROOT / "ui"
    render(256).save(ui / "src/icon.png")
    render(32).save(ui / "src-tauri/icons/tray.png")
    sizes = [16, 24, 32, 48, 64, 128, 256]
    render(256).save(ui / "src-tauri/icons/icon.ico", sizes=[(s, s) for s in sizes],
                     append_images=[render(s) for s in sizes[:-1]])
    import io
    big = on((0, 0, 0), render(200))
    small = on((0xE6, 0xE6, 0xE6), render(50)).quantize(256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)
    pal = small.getpalette()[:768]
    small.putpalette(pal + [0] * (768 - len(pal)))  # a full 256-entry palette keeps the header's size and offset
    out = {}
    for name, img, kw in [("firmware-logo.bmp", big, {}), ("firmware-logo-50.bmp", small, {"bits": 8})]:
        buf = io.BytesIO(); img.save(buf, "BMP", **kw)
        path = ROOT / "scripts" / name
        if buf.getvalue()[:30] != path.read_bytes()[:30]:
            raise SystemExit(f"{path}: header changed, firmware-logo.ps1 would no longer find the old bitmap")
        out[path] = buf.getvalue()
    for path, data in out.items():  # both checked before either is written: the firmware never gets a mixed pair
        path.write_bytes(data)
    print("rasters written")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "trace":
        trace(sys.argv[2])
    elif len(sys.argv) != 1:
        raise SystemExit("usage: logo-assets.py [trace <drawing.png>]")
    rasters()
