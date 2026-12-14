#!/usr/bin/env python3
"""Make the 46x32 icon shown on the SoundTouch display for the Qobuz source.

  make-oled-icon.py generic OUT.png      original "Q + note" icon (shipped as assets/qobuz-oled-generic.png)
  make-oled-icon.py official OUT.png     render the "qobuz" wordmark from play.qobuz.com/favicon.svg,
                                         like Bose does for Spotify / Amazon Music. The logo is a Qobuz
                                         trademark: it is downloaded on your machine, not shipped here.
  make-oled-icon.py preview IN.png OUT.png   4x preview

Bose display icons are 46x32, white on black, crisp 1-bit look.
Requires Pillow; `official` also needs ImageMagick (`magick`) to rasterise the SVG.
"""
import subprocess
import sys
import tempfile
import urllib.request

from PIL import Image, ImageDraw, ImageFilter

W, H = 46, 32


def generic(out):
    s = 8
    im = Image.new("L", (W * s, H * s), 0)
    d = ImageDraw.Draw(im)
    cx, cy, r, t = W * s // 2, H * s // 2, 13 * s, 4 * s
    d.ellipse([cx - r, cy - r, cx + r, cy + r], fill=255)
    d.ellipse([cx - r + t, cy - r + t, cx + r - t, cy + r - t], fill=0)
    d.line([(cx + 3 * s, cy + 3 * s), (cx + r + 2 * s, cy + r + s)], fill=255, width=4 * s)
    d.ellipse([cx - 4 * s, cy, cx, cy + 4 * s], fill=255)
    d.rectangle([cx - s, cy - 6 * s, cx, cy + 2 * s], fill=255)
    d.polygon([(cx, cy - 6 * s), (cx + 4 * s, cy - 4 * s), (cx, cy - 3 * s)], fill=255)
    im.resize((W, H), Image.LANCZOS).convert("RGB").save(out)


def official(out):
    with tempfile.TemporaryDirectory() as tmp:
        svg, png = f"{tmp}/favicon.svg", f"{tmp}/hires.png"
        req = urllib.request.Request("https://play.qobuz.com/favicon.svg", headers={"User-Agent": "Mozilla/5.0"})
        open(svg, "wb").write(urllib.request.urlopen(req, timeout=20).read())
        subprocess.run(["magick", "-density", "1200", "-background", "black", svg, "-resize", "2048x2048",
                        "-flatten", "-colorspace", "gray", png], check=True)
        mask = Image.open(png).convert("L").point(lambda v: 255 if v > 128 else 0)
        text = mask.crop(mask.getbbox())
    # fit the wordmark in 44x20, keep the thin 1-px strokes of the original
    r = min(44 / text.size[0], 20 / text.size[1])
    tw, th = round(text.size[0] * r), round(text.size[1] * r)
    small = text.resize((tw * 8, th * 8), Image.LANCZOS).resize((tw, th), Image.BOX)
    small = small.point(lambda v: 255 if v > 90 else 0)
    im = Image.new("L", (W, H), 0)
    im.paste(small, ((W - tw) // 2, (H - th) // 2))
    im.convert("RGB").save(out)


def preview(src, out):
    Image.open(src).resize((W * 4, H * 4), Image.NEAREST).save(out)


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    {"generic": lambda: generic(sys.argv[2]), "official": lambda: official(sys.argv[2]),
     "preview": lambda: preview(sys.argv[2], sys.argv[3])}[sys.argv[1]]()
