"""Makes the Litebrisk IDE icons from the logo.

    python assets/make_icon.py [original.png]

With the 2048x2048 original as the argument, it first writes `assets/logo.png`: the rounded
square cut out of the original, with a clean edge, at 1024x1024. Without an argument it
starts from that file. Then it writes `assets/litebrisk-ide.png` (256x256, used by the
installer), `assets/litebrisk-ide.ico` (16 to 256 pixels, the exe icon) and
`docs/images/litebrisk-ide-logo.png` (the README). Needs Pillow.
"""

import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFilter

HERE = Path(__file__).parent
MASTER = HERE / "logo.png"
# Where the rounded square sits in the 2048x2048 original, and its corner radius.
BOX = (235, 235, 1814, 1814)
RADIUS = 320
# The edge of the original has a dark fringe: the mask cuts this far inside it.
INSET = 6


def master_from(original: Path) -> Image.Image:
    img = Image.open(original).convert("RGBA").crop(BOX)
    # The mask is drawn four times larger and scaled down, for a smooth edge.
    n = img.width * 4
    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).rounded_rectangle((INSET * 4, INSET * 4, n - 1 - INSET * 4, n - 1 - INSET * 4), radius=(RADIUS - INSET) * 4, fill=255)
    mask = mask.resize(img.size, Image.LANCZOS)
    # The original's own edge, pulled in a few pixels: the corners are not quite circles, and
    # the pixels outside them are grey.
    own = img.getchannel("A").point(lambda a: 255 if a == 255 else 0).filter(ImageFilter.MinFilter(7)).filter(ImageFilter.GaussianBlur(1.5))
    img.putalpha(ImageChops.darker(mask, own))
    return img.resize((1024, 1024), Image.LANCZOS)


def icon(master: Image.Image, size: int) -> Image.Image:
    """`size` pixels square, with a small margin as Windows icons have (none at 24 and below)."""
    margin = 0 if size <= 24 else round(size * 0.04)
    inner = size - 2 * margin
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.alpha_composite(master.resize((inner, inner), Image.LANCZOS), (margin, margin))
    return out


def main():
    if len(sys.argv) > 1:
        master = master_from(Path(sys.argv[1]))
        master.save(MASTER, optimize=True)
    master = Image.open(MASTER).convert("RGBA")
    icon(master, 256).save(HERE / "litebrisk-ide.png", optimize=True)
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = [icon(master, s) for s in sizes]
    images[-1].save(HERE / "litebrisk-ide.ico", sizes=[(s, s) for s in sizes], append_images=images[:-1])
    master.resize((256, 256), Image.LANCZOS).save(HERE.parent / "docs" / "images" / "litebrisk-ide-logo.png", optimize=True)


if __name__ == "__main__":
    main()
