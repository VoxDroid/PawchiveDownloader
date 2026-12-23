// Draws the link previews: the pictures a chat or a social site shows next
// to a link to the project.
//
//   node site/media-tools/cards.mjs [folder for the extension's preview]
//
// It writes site/static/og.png (1200 x 630, the website's) and
// assets/social-preview.png (1280 x 640, for the README and for the
// repository's Settings > General > Social preview). Given the extension's
// checkout, it also writes assets/social-preview.png there. The app in them
// is the website's own screenshot, so run shots.mjs first.
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { chromium } from '@playwright/test';
import * as art from '../lib/art.mjs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '../..');
const extension = process.argv[2];

const file = (path) => pathToFileURL(join(ROOT, path)).href;
const font = (weight, name) =>
  `@font-face{font-family:Mono;font-weight:${weight};src:url(${file(`public/fonts/JetBrainsMonoNerdFont-${name}.woff2`)})}`;

const FONTS = font(500, 'Medium') + font(700, 'Bold');
const PAW = file('assets/icon-512.png');
const CAT = await art.mascot('standard', 'cat');
// Its server watches the whole project, which slows the browser down.
await art.done();

const APP = {
  title: 'The downloader<br>for Pawchive,<br>Kemono and<br>Coomer.',
  tags: ['Windows', 'macOS', 'Linux', 'Android'],
  note: 'Free and open source',
  picture: file('site/media/shots/en/hero.webp'),
  css: `.shot{left:47.5%;top:27%;width:1000px;height:625px}
.cat{left:57%;top:calc(27% - 126px)}`,
};
const EXTENSION = {
  title: 'Download it<br>right in your<br>browser.',
  tags: ['Chrome', 'Edge', 'Firefox'],
  note: 'For Pawchive, Kemono and Coomer',
  picture: file('site/media/shots/en/extension.webp'),
  css: `.shot{right:0;top:0;width:560px;height:100%;object-fit:cover;object-position:right top}
.violet{clip-path:polygon(14% 0,100% 0,100% 100%,0 100%)}
.cat{display:none}`,
};

const page = (
  { title, tags, note, picture, css },
  name,
) => `<!doctype html><meta charset="utf-8"><style>
${FONTS}
*{box-sizing:border-box;margin:0}
body{position:relative;overflow:hidden;width:100vw;height:100vh;background:#1f1c2b;color:#fdf9f0;font-family:Mono;letter-spacing:-.02em}
.violet{position:absolute;inset:0 0 0 49%;background:#8b7cf6;clip-path:polygon(16% 0,100% 0,100% 100%,0 100%)}
.shot{position:absolute;box-shadow:0 26px 70px rgb(10 6 30/.5)}
.cat{position:absolute;width:170px;height:132px;--look-a:#ff8f3f;--look-b:#ffd9b0;--look-b2:#ff6f7d;--look-line:#16121f}
.text{position:absolute;left:56px;top:50px}
.brand{display:flex;align-items:center;gap:18px;font:700 27px/1.05 Mono}
.brand img{width:66px;height:66px}
h1{margin-top:44px;font:700 61px/1.05 Mono;letter-spacing:-.045em}
p{margin-top:26px;color:#ff7a3d;font:700 23px/1.3 Mono}
ul{position:absolute;left:0;bottom:0;display:flex;padding:0;list-style:none}
li{display:grid;place-items:center;height:76px;padding:0 28px;font:700 22px/1 Mono}
li:nth-child(1){padding-left:56px;background:#ff6b35;color:#170f2c}
li:nth-child(2){background:#fbefdb;color:#1a1430}
li:nth-child(3){background:#3d3470}
li:nth-child(4){background:#0d0c12}
${css}</style>
<div class="violet"></div><img class="shot" src="${picture}">${CAT}
<div class="text"><div class="brand"><img src="${PAW}"><span>${name}</span></div>
<h1>${title}</h1><p>${note}</p></div>
<ul>${tags.map((t) => `<li>${t}</li>`).join('')}</ul>`;

const WORK = join(ROOT, 'site/.media-work');
mkdirSync(WORK, { recursive: true });
const HTML = join(WORK, 'card.html');
const browser = await chromium.launch();
async function draw(card, name, width, height, path) {
  const tab = await browser.newPage({ viewport: { width, height } });
  writeFileSync(HTML, page(card, name));
  await tab.goto(pathToFileURL(HTML).href);
  await tab.evaluate(() => document.fonts.ready);
  await tab.screenshot({ path });
  await tab.close();
  console.log(`${path} ${width}x${height}`);
}
const APP_NAME = 'Pawchive<br>Downloader';
await draw(APP, APP_NAME, 1200, 630, join(ROOT, 'site/static/og.png'));
await draw(APP, APP_NAME, 1280, 640, join(ROOT, 'assets/social-preview.png'));
if (extension)
  await draw(
    EXTENSION,
    'Pawchive Downloader<br>browser extension',
    1280,
    640,
    join(extension, 'assets/social-preview.png'),
  );
rmSync(HTML);
await browser.close();
