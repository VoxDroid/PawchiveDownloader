"""Cuts the Japanese, Korean and Chinese font of the Linux app out of Noto Sans CJK.

Windows, macOS and Android come with such fonts. A Linux without one would show
empty boxes for these names. One weight: a browser makes the bold one from it.

Usage (needs fonttools + brotli):
    python scripts/subset-cjk.py <NotoSansCJKjp-Medium.otf>

From https://github.com/notofonts/noto-cjk (Sans/OTF/Japanese). Font license:
SIL Open Font License 1.1, which stays in the font.
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parent.parent
FAMILY = "PDL CJK"
RANGES = [
    (0x2E80, 0x2FDF),  # radicals
    (0x3000, 0x33FF),  # punctuation, kana, bopomofo, jamo, enclosed letters
    (0x4E00, 0x9FFF),  # ideographs
    (0xAC00, 0xD7A3),  # hangul
    (0xF900, 0xFAFF),  # compatibility ideographs
    (0xFE30, 0xFE4F),
    (0xFF00, 0xFFEF),  # full and half width forms
]


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    options = subset.Options()
    options.flavor = "woff2"
    options.layout_features = ["kern", "ccmp", "ljmo", "vjmo", "tjmo"]
    options.hinting = False
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    options.drop_tables += ["vhea", "vmtx", "VORG", "BASE"]
    font = TTFont(sys.argv[1], lazy=True)
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=[cp for lo, hi in RANGES for cp in range(lo, hi + 1)])
    subsetter.subset(font)
    for record in font["name"].names:
        if record.nameID in (1, 4):
            record.string = FAMILY
        elif record.nameID in (3, 6):
            record.string = FAMILY.replace(" ", "")
    target = ROOT / "src/ui/fonts/cjk.woff2"
    target.parent.mkdir(parents=True, exist_ok=True)
    font.flavor = "woff2"
    font.save(target)
    print(f"{target.relative_to(ROOT)}  {target.stat().st_size // 1024} KiB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
