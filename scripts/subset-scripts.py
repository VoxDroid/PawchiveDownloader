"""Cuts the Thai, Arabic, Hebrew and Devanagari fonts of the Linux app out of Noto Sans.

The app speaks Thai, and creators have names in all four. A Linux without such
fonts (WSL, a bare install) would show empty boxes; Windows, macOS and Android
come with them. One weight, as for Japanese, Korean and Chinese.

Usage (needs fonttools + brotli):
    python scripts/subset-scripts.py <folder with the fonts>

The folder holds NotoSansThai, NotoSansArabic, NotoSansHebrew and
NotoSansDevanagari (.ttf, .otf or .woff2, variable or Regular), from
https://github.com/notofonts. Font license: SIL Open Font License 1.1, which
stays in the fonts.
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

ROOT = Path(__file__).resolve().parent.parent
FAMILY = "PDL Scripts"
# The joiners and the dotted circle are what shaping needs beside the letters.
SHARED = [(0x200C, 0x200F), (0x25CC, 0x25CC)]
SCRIPTS = {
    "Thai": [(0x0E00, 0x0E7F)],
    "Arabic": [(0x0600, 0x06FF), (0x0750, 0x077F), (0x08A0, 0x08FF), (0xFB50, 0xFDFF),
               (0xFE70, 0xFEFF)],
    "Hebrew": [(0x0590, 0x05FF), (0xFB1D, 0xFB4F)],
    "Devanagari": [(0x0900, 0x097F), (0xA8E0, 0xA8FF)],
}


def cut(source: Path, ranges: list[tuple[int, int]], target: Path) -> None:
    font = TTFont(source)
    if "fvar" in font:
        font = instancer.instantiateVariableFont(font, {"wght": 500, "wdth": 100})
    options = subset.Options()
    options.flavor = "woff2"
    # Every feature: these scripts are not readable without their shaping.
    options.layout_features = ["*"]
    options.hinting = False
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    subsetter = subset.Subsetter(options)
    subsetter.populate(
        unicodes=[cp for lo, hi in ranges + SHARED for cp in range(lo, hi + 1)]
    )
    subsetter.subset(font)
    for record in font["name"].names:
        if record.nameID in (1, 4):
            record.string = FAMILY
        elif record.nameID in (3, 6):
            record.string = FAMILY.replace(" ", "")
    font.flavor = "woff2"
    font.save(target)


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    folder = Path(sys.argv[1])
    for script, ranges in SCRIPTS.items():
        found = sorted(folder.glob(f"NotoSans{script}[-.]*"))
        if not found:
            print(f"No NotoSans{script} font in {folder}")
            return 1
        target = ROOT / f"src/ui/fonts/{script.lower()}.woff2"
        cut(found[0], ranges, target)
        print(f"{target.relative_to(ROOT)}  {target.stat().st_size // 1024} KiB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
