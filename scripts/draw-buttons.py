"""Draws the download buttons on the project pages.

    pip install fonttools brotli Pillow
    python scripts/draw-buttons.py [the extension's checkout]

Writes assets/download-button.svg and assets/extension-download-button.svg,
and, given the extension's checkout, the two buttons over there. The letters
are turned into shapes, so a button looks the same on every computer.
"""

import base64
import io
import sys
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
FONT = TTFont(ROOT / "public/fonts/JetBrainsMonoNerdFont-Bold.woff2")
UNIT = FONT["head"].unitsPerEm

INK, PAPER = "#170f2c", "#fbf8f0"
FRAME, ORANGE, VIOLET = "#3d3470", "#ff6b35", "#8b7cf6"


def words(text, x, y, size, fill, spacing=0.0):
    """One line of text as a path, its baseline at y."""
    glyphs, cmap, k = FONT.getGlyphSet(), FONT.getBestCmap(), size / UNIT
    pen = SVGPathPen(glyphs, ntos=lambda n: f"{n:.2f}".rstrip("0").rstrip("."))
    for letter in text:
        glyph = glyphs[cmap[ord(letter)]]
        glyph.draw(TransformPen(pen, (k, 0, 0, -k, x, y)))
        x += glyph.width * k + spacing
    return f'<path fill="{fill}" d="{pen.getCommands()}"/>'


def paw():
    picture = Image.open(ROOT / "assets/icon-512.png").convert("RGBA")
    out = io.BytesIO()
    picture.resize((168, 168), Image.LANCZOS).save(out, "PNG", optimize=True)
    return base64.b64encode(out.getvalue()).decode()


def button(title, small, name, line, body, ink):
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="400" height="88" viewBox="0 0 400 88" role="img" aria-labelledby="title">
  <title id="title">{title}</title>
  <path fill="{FRAME}" d="M0 0h88v88H0z"/>
  <image x="16" y="16" width="56" height="56" href="data:image/png;base64,{PAW}"/>
  <path fill="{body}" d="M88 0h240v88H88z"/>
  {words(small, 106, 28, 11.5, ink, 0.6)}
  {words(name, 105, 53, 19.5, ink, -0.6)}
  {words(line, 106, 72, 10.5, ink)}
  <path fill="{PAPER}" d="M328 0h72v88h-72z"/>
  <path fill="none" stroke="{INK}" stroke-width="5" d="M364 23v25M352 37l12 12 12-12M346 51v13h36V51"/>
</svg>
"""


PAW = paw()
APP = (
    "Download Pawchive Downloader for Windows, macOS, Linux and Android",
    "DOWNLOAD THE APP",
    "Pawchive Downloader",
    "Windows macOS Linux Android",
    ORANGE,
    INK,
)
EXTENSION = (
    "Get the Pawchive Downloader browser extension for Chrome, Edge and Firefox",
    "BROWSER EXTENSION",
    "Pawchive Downloader",
    "Chrome Edge Firefox",
    VIOLET,
    INK,
)

files = [
    (ROOT / "assets/download-button.svg", APP),
    (ROOT / "assets/extension-download-button.svg", EXTENSION),
]
if len(sys.argv) > 1:
    other = Path(sys.argv[1]) / "assets"
    files += [(other / "app-download-button.svg", APP), (other / "download-button.svg", EXTENSION)]
for path, parts in files:
    path.write_text(button(*parts), encoding="utf-8", newline="\n")
    print(path, path.stat().st_size)
