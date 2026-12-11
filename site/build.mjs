// Builds the website into site/dist: a home page and a guide in each of the
// app's nine languages, the live demo, and a 404 page. No dependencies beyond
// the app's own (vite, to load the hand-drawn icons). Run from the repo root:
//   node site/build.mjs            (BASE=/PawchiveDownloader/ by default)
//   node site/build.mjs --no-demo  (skip rebuilding the live demo)
import { execFileSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import * as art from './lib/art.mjs';
import { CHECKED, ROWS, TOOLS } from './lib/compare.mjs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const SITE = join(ROOT, 'site');
const DIST = join(SITE, 'dist');
const BASE = process.env.BASE ?? '/PawchiveDownloader/';
const ORIGIN = process.env.ORIGIN ?? 'https://voxdroid.github.io';
const WITH_DEMO = !process.argv.includes('--no-demo');

const KOFI = 'https://ko-fi.com/izeno/shop/pawchivedownloader';
const REPO = 'https://github.com/VoxDroid/PawchiveDownloader';
const EXT_REPO = 'https://github.com/VoxDroid/PawchiveDownloader-BrowserExtension';
const KEMONO_REPO = 'https://github.com/VoxDroid/KemonoDownloader';
const BLOB = `${REPO}/blob/main`;

const VERSION = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8')).version;

// App locale, site folder, html lang, name in its own language.
const LOCALES = [
  ['en', '', 'en', 'English'],
  ['ja', 'ja', 'ja', '日本語'],
  ['ko', 'ko', 'ko', '한국어'],
  ['zh_CN', 'zh-cn', 'zh-CN', '简体中文'],
  ['es', 'es', 'es', 'Español'],
  ['pt_BR', 'pt-br', 'pt-BR', 'Português (Brasil)'],
  ['ru', 'ru', 'ru', 'Русский'],
  ['de', 'de', 'de', 'Deutsch'],
  ['fr', 'fr', 'fr', 'Français'],
].map(([code, dir, tag, name]) => ({ code, dir, tag, name }));

const LOOKS = ['sticker', 'ink', 'sketchbook', 'riso', 'blueprint', 'neon'];

// ------------------------------------------------------------------ helpers

const esc = (s) =>
  String(s).replace(
    /[&<>"']/g,
    (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c],
  );

/** Escapes, then turns `code` and **bold** into markup. */
const md = (s) =>
  esc(s)
    .replace(/`([^`]+)`/g, '<code>$1</code>')
    .replace(/\*\*(.+?)\*\*/g, '<strong>$1</strong>');

const fill = (s, vars) => s.replace(/\{(\w+)\}/g, (m, k) => (k in vars ? vars[k] : m));

const read = (p) => JSON.parse(readFileSync(p, 'utf8'));

function write(path, text) {
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, text);
}

/** Relative path from a page's folder to the site root, ending in a slash. */
const up = (pageDir) => (pageDir ? '../'.repeat(pageDir.split('/').filter(Boolean).length) : './');

// ------------------------------------------------------------------ inputs

/** Fills keys a translation doesn't have yet from English. */
function withFallback(en, loc) {
  if (Array.isArray(en))
    return Array.isArray(loc) && loc.length === en.length
      ? en.map((v, i) => withFallback(v, loc[i]))
      : en;
  if (en && typeof en === 'object') {
    const out = {};
    for (const k of Object.keys(en)) out[k] = withFallback(en[k], loc?.[k]);
    return out;
  }
  return loc ?? en;
}
const enContent = read(join(SITE, 'content', 'en.json'));
const content = Object.fromEntries(
  LOCALES.map((l) => [
    l.code,
    withFallback(enContent, read(join(SITE, 'content', `${l.code}.json`))),
  ]),
);
const appText = Object.fromEntries(
  LOCALES.map((l) => [l.code, read(join(ROOT, 'src/lib/i18n/locales', `${l.code}.json`))]),
);

const HELP = [
  ['start', 'rocket', 'basics'],
  ['post', 'document', 'basics'],
  ['creator', 'account', 'basics'],
  ['batch', 'playlistPlus', 'basics'],
  ['search', 'search', 'basics'],
  ['sites', 'earth', 'basics'],
  ['formats', 'folderZip', 'features'],
  ['queue', 'queue', 'features'],
  ['resume', 'fileCheck', 'features'],
  ['preview', 'eyeOff', 'features'],
  ['watch', 'eye', 'features'],
  ['favorites', 'starOutline', 'features'],
  ['filters', 'filter', 'features'],
  ['naming', 'rename', 'features'],
  ['organize', 'tools', 'features'],
  ['schedule', 'clock', 'features'],
  ['library', 'database', 'features'],
  ['outside', 'external', 'features'],
  ['gallery', 'thumbnails', 'features'],
  ['portable', 'harddisk', 'features'],
  ['bridge', 'web', 'features'],
  ['network', 'network', 'features'],
  ['tray', 'tray', 'features'],
  ['polite', 'shield', 'help'],
  ['trouble', 'warning', 'help'],
  ['privacy', 'shieldLock', 'help'],
];

const SHORTCUTS = [
  ['Ctrl+L', 'shortcut.focusLink'],
  ['Ctrl+V', 'shortcut.paste'],
  ['Ctrl+Shift+B', 'shortcut.batch'],
  ['Ctrl+B', 'shortcut.sidebar'],
  ['Ctrl+1 … Ctrl+9', 'shortcut.pages'],
  ['Ctrl+,', 'shortcut.settings'],
  ['Ctrl+F', 'shortcut.search'],
  ['Alt+← / →', 'shortcut.history'],
  ['Shift+Click', 'shortcut.range'],
  ['Enter', 'shortcut.openPost'],
];

const TOKENS = [
  'site',
  'service',
  'creator',
  'creator_id',
  'post_id',
  'title',
  'published',
  'added',
  'date',
  'index',
  'count',
  'name',
  'filename',
  'ext',
  'hash',
  'role',
];

const typesTs = readFileSync(join(ROOT, 'src/lib/types.ts'), 'utf8');
const template = (key) => typesTs.match(new RegExp(`${key}: '([^']+)'`))[1];
const DEFAULT_NAMES = {
  folder: template('folderTemplate'),
  file: template('fileTemplate'),
  zip: template('archiveTemplate'),
};

/** Media made by site/media scripts, if they exist. */
const mediaDir = join(SITE, 'media');
const hasMedia = (p) => existsSync(join(mediaDir, p));
const shot = (loc, name) =>
  hasMedia(`shots/${loc}/${name}.webp`) ? `shots/${loc}/${name}.webp` : `shots/en/${name}.webp`;

// ------------------------------------------------------------------ art

const iconCache = new Map();
async function icon(name, look = 'sticker') {
  const key = `${look}:${name}`;
  if (!iconCache.has(key)) iconCache.set(key, await art.icon(name, look, 'ic'));
  return iconCache.get(key);
}
/** An icon that the look switcher redraws. */
const ic = async (name) => `<span class="i" data-icon="${name}">${await icon(name)}</span>`;

// ------------------------------------------------------------------ chrome

function hreflangs(page) {
  return LOCALES.map(
    (l) =>
      `<link rel="alternate" hreflang="${l.tag}" href="${ORIGIN}${BASE}${l.dir ? `${l.dir}/` : ''}${page}">`,
  )
    .concat(`<link rel="alternate" hreflang="x-default" href="${ORIGIN}${BASE}${page}">`)
    .join('\n');
}

function head({ loc, c, title, description, page, root }) {
  const url = `${ORIGIN}${BASE}${loc.dir ? `${loc.dir}/` : ''}${page}`;
  return `<!doctype html>
<html lang="${loc.tag}" data-look="sticker">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(title)}</title>
<meta name="description" content="${esc(description)}">
<meta name="theme-color" content="#1c1736">
<link rel="canonical" href="${url}">
${hreflangs(page)}
<meta property="og:type" content="website">
<meta property="og:title" content="${esc(title)}">
<meta property="og:description" content="${esc(description)}">
<meta property="og:url" content="${url}">
<meta property="og:image" content="${ORIGIN}${BASE}assets/og.png">
<meta name="twitter:card" content="summary_large_image">
<link rel="icon" type="image/png" sizes="64x64" href="${root}assets/icon-64.png">
<link rel="apple-touch-icon" href="${root}assets/icon-180.png">
<link rel="preload" href="${root}assets/fonts/JetBrainsMonoNerdFont-Regular.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="${root}assets/fonts/JetBrainsMonoNerdFont-Bold.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="${root}assets/site.css?v=${STAMP}">
<script>try{var l=localStorage.getItem('pd-look');if(l&&l!=='sticker'&&${JSON.stringify(LOOKS)}.includes(l))document.documentElement.dataset.look=l}catch(e){}</script>
<script defer src="${root}assets/site.js?v=${STAMP}"></script>
</head>`;
}

function langMenu(loc, c, page, root) {
  const items = LOCALES.map(
    (l) =>
      `<li><a href="${root}${l.dir ? `${l.dir}/` : ''}${page}" hreflang="${l.tag}" lang="${l.tag}"${
        l.code === loc.code ? ' aria-current="true"' : ''
      }>${esc(l.name)}</a></li>`,
  ).join('');
  return `<details class="langs">
<summary aria-label="${esc(c.nav.language)}"><span class="i" data-icon="language">${LANG_ICON}</span><span>${esc(loc.name)}</span></summary>
<ul>${items}</ul>
</details>`;
}

let LANG_ICON = '';

async function header({ loc, c, page, root, home }) {
  const here = home ? '' : `${root}${loc.dir ? `${loc.dir}/` : ''}`;
  const link = (id, label) => `<li><a href="${here}#${id}">${esc(label)}</a></li>`;
  return `<a class="skip" href="#main">${esc(c.nav.skip)}</a>
<header class="top">
<div class="bar">
<a class="brand" href="${root}${loc.dir ? `${loc.dir}/` : ''}" aria-label="${esc(c.nav.home)}"><img src="${root}assets/icon-64.png" width="40" height="40" alt=""><span>Pawchive<br>Downloader</span></a>
<button class="menu-btn" type="button" aria-expanded="false" aria-controls="nav" data-open="${esc(c.nav.menu)}" data-close="${esc(c.nav.close)}"><span class="i" data-icon="menu">${await icon('menu')}</span><span class="label">${esc(c.nav.menu)}</span></button>
<nav id="nav" aria-label="${esc(c.nav.menu)}">
<ul>
${link('features', c.nav.features)}
${link('film', c.nav.film)}
${link('demo', c.nav.demo)}
${link('looks', c.nav.looks)}
${link('android', c.nav.android)}
${link('extension', c.nav.extension)}
<li><a href="${root}${loc.dir ? `${loc.dir}/` : ''}guide/"${page === 'guide/' ? ' aria-current="page"' : ''}>${esc(c.nav.guide)}</a></li>
</ul>
${langMenu(loc, c, page, root)}
<a class="btn primary small" href="${KOFI}">${await ic('download')}<span>${esc(c.nav.download)}</span></a>
</nav>
</div>
</header>
<div class="lang-banner" hidden></div>`;
}

function footer({ loc, c, page, root }) {
  const f = c.footer;
  const langs = LOCALES.map(
    (l) =>
      `<a href="${root}${l.dir ? `${l.dir}/` : ''}${page}" hreflang="${l.tag}" lang="${l.tag}"${
        l.code === loc.code ? ' aria-current="true"' : ''
      }>${esc(l.name)}</a>`,
  ).join(' ');
  return `<footer class="foot">
<div class="wrap">
<div class="foot-top">
<p class="made"><img src="${root}assets/icon-64.png" width="32" height="32" alt="">${esc(f.made)}</p>
<ul class="foot-links">
<li><a href="${KOFI}">${esc(f.links.kofi)}</a></li>
<li><a href="${REPO}">${esc(f.links.github)}</a></li>
<li><a href="${BLOB}/CHANGELOG.md">${esc(f.links.changelog)}</a></li>
<li><a href="${BLOB}/PRIVACY.md">${esc(f.links.privacy)}</a></li>
<li><a href="${REPO}/issues">${esc(f.links.issues)}</a></li>
<li><a href="${BLOB}/LICENSE">${esc(f.links.license)}</a></li>
</ul>
</div>
<p class="foot-langs"><span>${esc(f.languages)}</span> ${langs}</p>
<p class="disclaimer">${md(f.disclaimer)}</p>
<p class="credits">${md(f.credits)}</p>
</div>
</footer>`;
}

// ------------------------------------------------------------------ home

async function home(loc) {
  const c = content[loc.code];
  const page = '';
  const pageDir = loc.dir;
  const root = up(pageDir);
  const m = `${root}media/`;
  const tilt = (i) => [-2, 1.5, -1, 2, -1.5, 1, 2.5, -2.5][i % 8];

  const glance = c.glance.items
    .map(
      (g, i) =>
        `<li class="peel tone-${i % 6}" style="--r:${tilt(i)}deg"><b>${esc(g.big)}</b><span>${md(g.small)}</span></li>`,
    )
    .join('');

  const steps = c.steps.items
    .map(
      (s, i) =>
        `<li><span class="num" aria-hidden="true">${i + 1}</span><h3>${md(s.title)}</h3><p>${md(s.body)}</p></li>`,
    )
    .join('');

  const groups = [];
  for (const g of c.features.groups) {
    const items = [];
    for (const it of g.items) {
      items.push(
        `<li class="feat">${await ic(it.icon)}<div><h4>${md(it.title)}</h4><p>${md(it.body)}</p></div></li>`,
      );
    }
    groups.push(`<section class="fgroup" id="f-${g.id}" aria-labelledby="fh-${g.id}">
<h3 id="fh-${g.id}" class="tab">${md(g.title)}</h3>
<ul class="feats">${items.join('')}</ul>
</section>`);
  }

  const hosts = c.hosts.items
    .map(
      (h, i) =>
        `<li class="tag" style="--r:${tilt(i + 3)}deg"><b>${esc(h.name)}</b><span>${md(h.body)}</span></li>`,
    )
    .join('');

  const chapters = c.film.items
    .map(
      (ch, i) =>
        `<li><button type="button" data-t="${FILM.chapters[i] ?? 0}"><span class="time">${clock(FILM.chapters[i] ?? 0)}</span>${esc(ch.label)}</button></li>`,
    )
    .join('');
  const film = FILM.ready
    ? `<figure class="film sticker">
<video controls preload="none" playsinline poster="${m}film/poster.webp" width="1440" height="810" data-film>
<source src="${m}film/film.mp4" type="video/mp4">
${LOCALES.map(
  (l) =>
    `<track kind="captions" srclang="${l.tag}" label="${esc(l.name)}" src="${m}film/captions-${l.code}.vtt"${
      l.code === loc.code ? ' default' : ''
    }>`,
).join('\n')}
<p>${esc(c.film.noVideo)} <a href="${m}film/film.mp4" download>${esc(c.film.downloadVideo)}</a></p>
</video>
</figure>
<nav class="chapters" aria-label="${esc(c.film.chapters)}"><h3>${esc(c.film.chapters)}</h3><ol>${chapters}</ol></nav>`
    : `<p class="soon sticker">${esc(c.film.soon)}</p>`;

  const looks = [];
  for (const [i, l] of c.looks.items.entries()) {
    looks.push(`<li class="look" data-look-card="${l.id}" style="--r:${tilt(i + 1)}deg">
<div class="look-art" data-look="${l.id}">${await art.mascot(l.id, 'mascot')}<span class="look-ic">${await icon('download', l.id)}${await icon('paw', l.id)}${await icon('folder', l.id)}</span></div>
<h3>${esc(l.name)}</h3>
<p>${md(l.body)}</p>
<button type="button" class="btn secondary small" data-wear="${l.id}" aria-pressed="${l.id === 'sticker'}"><span class="off">${esc(c.looks.tryIt)}</span><span class="on">${esc(c.looks.wearing)}</span></button>
</li>`);
  }

  const androidPoints = c.android.points
    .map((p) => `<li><h3>${md(p.title)}</h3><p>${md(p.body)}</p></li>`)
    .join('');
  const androidSetup = c.android.setup
    .map(
      (s, i) =>
        `<li><span class="pill tone-${['req', 'rec', 'opt'][i]}">${esc(s.tag)}</span><h4>${md(s.title)}</h4><p>${md(s.body)}</p></li>`,
    )
    .join('');
  const phoneNames = ['start', 'creator', 'downloads', 'library'];
  const phones = c.android.shots
    .map(
      (alt, i) =>
        `<li style="--r:${tilt(i + 2)}deg"><img src="${m}${shot(loc.code, `phone-${phoneNames[i]}`)}" width="390" height="844" alt="${esc(alt)}" loading="lazy" decoding="async"></li>`,
    )
    .join('');

  const extSteps = c.extension.steps.map((s) => `<li>${md(s)}</li>`).join('');
  const carries = c.kemono.carries.map((s) => `<li>${md(s)}</li>`).join('');
  const switching = c.kemono.switch.map((s) => `<li>${md(s)}</li>`).join('');

  const cell = (v) => {
    if (v === 'y') return `<td class="y"><span>${esc(c.compare.yes)}</span></td>`;
    if (v === 'p') return `<td class="p"><span>${esc(c.compare.partly)}</span></td>`;
    if (v === 'n')
      return `<td class="n"><span aria-label="${esc(c.compare.notMentioned)}">–</span></td>`;
    if (v === 'off') return `<td class="p"><span>${esc(c.compare.off)}</span></td>`;
    if (c.compare.kinds[v]) return `<td>${esc(c.compare.kinds[v])}</td>`;
    return `<td>${esc(v)}</td>`;
  };
  const compareRows = ROWS.map(
    ([id, vals]) =>
      `<tr><th scope="row">${esc(c.compare.rows[id])}</th>${vals.map(cell).join('')}</tr>`,
  ).join('');
  const compareHead = TOOLS.map((t) =>
    t.self
      ? `<th scope="col" class="self">${esc(c.compare.thisApp)}</th>`
      : `<th scope="col"><a href="${t.url}" rel="noopener">${esc(t.name)}</a></th>`,
  ).join('');
  const checkedDate = new Intl.DateTimeFormat(loc.tag, {
    dateStyle: 'long',
    timeZone: 'UTC',
  }).format(new Date(CHECKED));

  const platforms = c.get.platforms
    .map((p) => `<li><b>${esc(p.os)}</b><span>${md(p.files)}</span></li>`)
    .join('');
  const firstRun = c.get.firstRun
    .map((p) => `<li><b>${esc(p.os)}</b><p>${md(p.body)}</p></li>`)
    .join('');
  const faq = c.faq.items
    .map((q) => `<details class="qa"><summary>${md(q.q)}</summary><p>${md(q.a)}</p></details>`)
    .join('');

  const html = `${head({ loc, c, title: c.meta.title, description: c.meta.description, page, root })}
<body class="home">
${await header({ loc, c, page, root, home: true })}
<main id="main">

<section class="hero wrap">
<div class="hero-text">
<p class="badge" style="--r:-3deg">${esc(fill(c.hero.badge, { version: VERSION }))}</p>
<h1>${md(c.hero.title)}</h1>
<p class="lead">${md(c.hero.lead)}</p>
<div class="actions">
<a class="btn primary" href="${KOFI}">${await ic('download')}<span>${esc(c.hero.download)}</span></a>
<a class="btn secondary" href="#demo">${await ic('cursor')}<span>${esc(c.hero.demo)}</span></a>
<a class="btn ghost" href="${REPO}">${await ic('github')}<span>${esc(c.hero.source)}</span></a>
</div>
<p class="note">${md(c.hero.note)}</p>
</div>
<div class="hero-art">
<figure class="screen sticker" style="--r:1.5deg">
<img src="${m}${shot(loc.code, 'hero')}" width="1440" height="900" alt="${esc(c.hero.shotAlt)}" fetchpriority="high" decoding="async">
</figure>
<div class="cat" data-mascot>${await art.mascot('sticker', 'mascot')}</div>
</div>
</section>

<section class="pitch wrap">
<h2>${md(c.pitch.title)}</h2>
<p>${md(c.pitch.body)}</p>
</section>

<section class="glance wrap" aria-labelledby="glance-h">
<h2 id="glance-h" class="vh">${esc(c.glance.title)}</h2>
<ul class="sheet">${glance}</ul>
</section>

<section id="film" class="filmsec wrap" aria-labelledby="film-h">
<h2 id="film-h">${md(c.film.title)}</h2>
<p class="lead">${md(c.film.lead)}</p>
<div class="film-grid">${film}</div>
</section>

<section class="steps wrap" aria-labelledby="steps-h">
<h2 id="steps-h">${md(c.steps.title)}</h2>
<ol class="path">${steps}</ol>
</section>

<section id="features" class="features wrap" aria-labelledby="features-h">
<h2 id="features-h">${md(c.features.title)}</h2>
<p class="lead">${md(c.features.lead)}</p>
${groups.join('\n')}
</section>

<section class="hosts wrap" aria-labelledby="hosts-h">
<h2 id="hosts-h">${md(c.hosts.title)}</h2>
<p class="lead">${md(c.hosts.lead)}</p>
<ul class="tags">${hosts}</ul>
<p class="aside">${await ic('lock')}<span>${md(c.hosts.passwords)}</span></p>
</section>

<section id="demo" class="demo wrap" aria-labelledby="demo-h">
<h2 id="demo-h">${md(c.demo.title)}</h2>
<p class="lead">${md(c.demo.lead)}</p>
<div class="demo-frame sticker" data-demo="${root}demo/?lang=${loc.code}&amp;look=sticker" data-phone="${root}demo/?lang=${loc.code}&amp;look=sticker&amp;platform=android" data-title="${esc(c.demo.frameTitle)}">
<img src="${m}${shot(loc.code, 'demo')}" width="1440" height="900" alt="" loading="lazy" decoding="async">
<button type="button" class="btn primary big" data-start>${await ic('play')}<span>${esc(c.demo.start)}</span></button>
<p class="loading" hidden>${esc(c.demo.loading)}</p>
</div>
<div class="demo-foot">
<p>${md(c.demo.pages)}</p>
<a class="btn ghost small" href="${root}demo/?lang=${loc.code}&amp;look=sticker" target="_blank" rel="noopener">${await ic('external')}<span>${esc(c.demo.open)}</span></a>
</div>
<p class="aside phone-only">${esc(c.demo.phone)}</p>
</section>

<section id="looks" class="looks wrap" aria-labelledby="looks-h">
<h2 id="looks-h">${md(c.looks.title)}</h2>
<p class="lead">${md(c.looks.lead)}</p>
<ul class="look-grid">${looks.join('')}</ul>
<p class="aside">${md(c.looks.standard)} <button type="button" class="linklike" data-wear="sticker" hidden>${esc(c.looks.reset)}</button></p>
</section>

<section id="android" class="android wrap" aria-labelledby="android-h">
<h2 id="android-h">${md(c.android.title)}</h2>
<p class="lead">${md(c.android.lead)}</p>
<ul class="phones">${phones}</ul>
<div class="cols">
<ul class="points">${androidPoints}</ul>
<div class="setup sticker">
<h3>${md(c.android.setupTitle)}</h3>
<ul>${androidSetup}</ul>
</div>
</div>
<p class="aside">${md(c.android.notOn)}</p>
</section>

<section id="extension" class="extension wrap" aria-labelledby="ext-h">
<div class="ext-text">
<h2 id="ext-h">${md(c.extension.title)}</h2>
<p class="lead">${md(c.extension.lead)}</p>
<ol class="nums">${extSteps}</ol>
<p class="aside">${await ic('shieldLock')}<span>${md(c.extension.local)}</span></p>
<div class="actions">
<a class="btn secondary" href="${EXT_REPO}">${await ic('web')}<span>${esc(c.extension.get)}</span></a>
<a class="btn ghost" href="${EXT_REPO}">${await ic('github')}<span>${esc(c.extension.repo)}</span></a>
</div>
</div>
<figure class="ext-art sticker" style="--r:-1.5deg"><img src="${m}${shot(loc.code, 'bridge')}" width="900" height="700" alt="" loading="lazy" decoding="async"></figure>
</section>

<section id="kemono" class="kemono wrap" aria-labelledby="kemono-h">
<h2 id="kemono-h">${md(c.kemono.title)}</h2>
<p class="lead">${md(c.kemono.lead)} <a href="${KEMONO_REPO}">KemonoDownloader</a></p>
<div class="three">
<div class="sticker card"><h3>${md(c.kemono.whyTitle)}</h3><p>${md(c.kemono.why)}</p></div>
<div class="sticker card"><h3>${md(c.kemono.carriesTitle)}</h3><ul class="ticks">${carries}</ul></div>
<div class="sticker card"><h3>${md(c.kemono.switchTitle)}</h3><ul class="ticks">${switching}</ul></div>
</div>
</section>

<section id="compare" class="compare wrap" aria-labelledby="compare-h">
<h2 id="compare-h">${md(c.compare.title)}</h2>
<p class="lead">${md(fill(c.compare.lead, { date: checkedDate }))}</p>
<div class="table-wrap sticker" tabindex="0" role="region" aria-labelledby="compare-h">
<table>
<thead><tr><td></td>${compareHead}</tr></thead>
<tbody>${compareRows}</tbody>
</table>
</div>
<p class="aside small">${esc(c.compare.sizesNote)} <a href="${BLOB}/docs/COMPARISON.md">${esc(c.compare.full)}</a></p>
</section>

<section id="privacy" class="privacy wrap" aria-labelledby="privacy-h">
<div class="sticker card big-card">
<h2 id="privacy-h">${md(c.privacy.title)}</h2>
${c.privacy.body.map((p) => `<p>${md(p)}</p>`).join('')}
<h3>${md(c.privacy.politeTitle)}</h3>
<p>${md(c.privacy.polite)}</p>
<p><a href="${BLOB}/PRIVACY.md">${esc(c.privacy.policy)}</a></p>
</div>
</section>

<section id="get" class="get wrap" aria-labelledby="get-h">
<h2 id="get-h">${md(c.get.title)}</h2>
<div class="get-grid">
<div class="sticker card kofi">
<h3>${md(c.get.kofiTitle)}</h3>
<p>${md(c.get.kofiBody)}</p>
<ul class="platforms">${platforms}</ul>
<a class="btn primary big" href="${KOFI}">${await ic('coffee')}<span>${esc(c.get.kofiButton)}</span></a>
</div>
<div class="sticker card build">
<h3>${md(c.get.buildTitle)}</h3>
<p>${md(c.get.buildBody)}</p>
<pre><code>git clone ${REPO}.git
cd PawchiveDownloader
pnpm install
pnpm tauri build</code></pre>
<p>${md(c.get.buildAfter)}</p>
<p><a href="${REPO}#building-it-yourself">${esc(c.get.buildGuide)}</a></p>
</div>
</div>
<h3 class="sub">${md(c.get.firstRunTitle)}</h3>
<ul class="firstrun">${firstRun}</ul>
</section>

<section id="faq" class="faq wrap" aria-labelledby="faq-h">
<h2 id="faq-h">${md(c.faq.title)}</h2>
${faq}
</section>

</main>
${footer({ loc, c, page, root })}
</body>
</html>
`;
  write(join(DIST, pageDir, 'index.html'), html);
}

// ------------------------------------------------------------------ guide

async function guide(loc) {
  const c = content[loc.code];
  const a = appText[loc.code];
  const en = appText.en;
  const t = (k) => a[k] ?? en[k] ?? k;
  const page = 'guide/';
  const pageDir = `${loc.dir ? `${loc.dir}/` : ''}guide`;
  const root = up(pageDir);
  const g = c.guide;

  const paras = (s) =>
    s
      .split('\n')
      .filter(Boolean)
      .map((p) => `<p>${esc(p)}</p>`)
      .join('');

  const groups = { basics: [], features: [], help: [] };
  const toc = { basics: [], features: [], help: [] };
  for (const [id, iconName, group] of HELP) {
    const title = t(`help.${id}.title`);
    const body = t(`help.${id}.body`);
    const andTitle = a[`help.${id}.title.android`];
    const andBody = a[`help.${id}.body.android`];
    const android =
      andBody && andBody !== body
        ? `<div class="android-note"><h4>${await ic('paw')}<span>${esc(g.android)}${andTitle && andTitle !== title ? `: ${esc(andTitle)}` : ''}</span></h4>${paras(andBody)}</div>`
        : '';
    groups[group]
      .push(`<article class="topic sticker" id="${id}" data-search="${esc(`${title} ${body} ${andBody ?? ''}`.toLowerCase())}">
<h3>${await ic(iconName)}<span>${esc(title)}</span><a class="anchor" href="#${id}" aria-label="#">#</a></h3>
${paras(body)}${android}
</article>`);
    toc[group].push(`<li><a href="#${id}">${esc(title)}</a></li>`);
  }

  const tokenRows = TOKENS.map(
    (k) =>
      `<tr><td><code>{${k}}</code></td><td>${esc(k === 'site' ? g.siteToken : t(`token.${k}`))}</td></tr>`,
  ).join('');
  const defaults = Object.entries(DEFAULT_NAMES)
    .map(
      ([k, v]) =>
        `<tr><th scope="row">${esc(g.namingKinds[k])}</th><td><code>${esc(v)}</code></td></tr>`,
    )
    .join('');
  const keys = SHORTCUTS.map(
    ([k, key]) =>
      `<tr><td>${k
        .split(' / ')
        .map((part) =>
          part
            .split('+')
            .map((x) => `<kbd>${esc(x)}</kbd>`)
            .join('+'),
        )
        .join(' / ')}</td><td>${esc(t(key))}</td></tr>`,
  ).join('');

  const sectionTitle = (k) => esc(t(`help.group.${k}`));
  const html = `${head({ loc, c, title: c.meta.guideTitle, description: c.meta.guideDescription, page, root })}
<body class="guide">
${await header({ loc, c, page, root, home: false })}
<main id="main" class="wrap guide-layout">
<aside class="toc">
<div class="toc-in sticker">
<label class="find"><span class="vh">${esc(g.search)}</span>${await ic('search')}<input type="search" placeholder="${esc(g.search)}" data-guide-search></label>
<nav aria-label="${esc(g.onThisPage)}">
${['basics', 'features', 'help'].map((k) => `<h2>${sectionTitle(k)}</h2><ul>${toc[k].join('')}</ul>`).join('')}
<h2>${esc(g.namingTitle)}</h2><ul><li><a href="#names">${esc(g.namingTitle)}</a></li><li><a href="#keys">${esc(g.shortcutsTitle)}</a></li></ul>
</nav>
</div>
</aside>
<div class="guide-body">
<p class="crumb"><a href="${root}${loc.dir ? `${loc.dir}/` : ''}">← ${esc(g.back)}</a></p>
<h1>${esc(g.title)}</h1>
<p class="lead">${md(g.lead)}</p>
<p class="empty sticker" hidden data-guide-empty>${esc(g.empty)}</p>
${['basics', 'features', 'help']
  .map(
    (k) =>
      `<section class="tgroup" aria-label="${sectionTitle(k)}"><h2 class="tab">${sectionTitle(k)}</h2>${groups[k].join('\n')}</section>`,
  )
  .join('\n')}
<section id="names" class="topic sticker wide" data-search="${esc(`${g.namingTitle} ${g.tokensTitle}`.toLowerCase())}">
<h2>${await ic('rename')}<span>${esc(g.namingTitle)}</span></h2>
<p>${md(g.namingLead)}</p>
<h3>${esc(g.namingDefaults)}</h3>
<div class="table-wrap"><table class="plain">${defaults}</table></div>
<h3>${esc(g.tokensTitle)}</h3>
<div class="table-wrap"><table class="plain"><thead><tr><th scope="col">${esc(g.tokenCol)}</th><th scope="col">${esc(g.meaningCol)}</th></tr></thead><tbody>${tokenRows}</tbody></table></div>
<p class="small">${md(g.tokensNote)}</p>
</section>
<section id="keys" class="topic sticker wide" data-search="${esc(`${g.shortcutsTitle} ctrl`.toLowerCase())}">
<h2>${await ic('keyboard')}<span>${esc(g.shortcutsTitle)}</span></h2>
<div class="table-wrap"><table class="plain"><thead><tr><th scope="col">${esc(g.keysCol)}</th><th scope="col">${esc(g.actionCol)}</th></tr></thead><tbody>${keys}</tbody></table></div>
<p class="small">${md(g.shortcutsNote)}</p>
</section>
</div>
</main>
${footer({ loc, c, page, root })}
</body>
</html>
`;
  write(join(DIST, pageDir, 'index.html'), html);
}

// ------------------------------------------------------------------ 404

async function notFound() {
  const loc = LOCALES[0];
  const c = content.en;
  const root = BASE;
  const others = LOCALES.slice(1)
    .map(
      (l) =>
        `<li lang="${l.tag}"><a href="${BASE}${l.dir}/">${esc(content[l.code].notFound.home)}</a> <span>(${esc(l.name)})</span></li>`,
    )
    .join('');
  const html = `${head({ loc, c, title: c.meta.notFoundTitle, description: c.notFound.body, page: '404.html', root })}
<body class="lost">
${await header({ loc, c, page: '', root, home: false })}
<main id="main" class="wrap lost-main">
<div class="cat big" data-mascot>${await art.mascot('sticker', 'mascot')}</div>
<h1>${esc(c.notFound.title)}</h1>
<p class="lead">${esc(c.notFound.body)}</p>
<p><a class="btn primary" href="${BASE}">${esc(c.notFound.home)}</a></p>
<ul class="lost-langs">${others}</ul>
</main>
${footer({ loc, c, page: '', root })}
</body>
</html>
`;
  write(
    join(DIST, '404.html'),
    html.replace(/<link rel="canonical"[^>]+>\n/, '').replace(/<link rel="alternate"[^>]+>\n/g, ''),
  );
}

// ------------------------------------------------------------------ assets

/** The look variables from the app's own stylesheet, for the look switcher. */
function lookVars() {
  const css = readFileSync(join(ROOT, 'src/ui/styles/looks.css'), 'utf8');
  const out = [];
  for (const look of LOOKS) {
    const start = css.indexOf(`[data-look='${look}'] {`);
    const end = css.indexOf('\n}', start);
    const body = css.slice(css.indexOf('{', start) + 1, end);
    out.push(`html[data-look='${look}'], [data-look='${look}'] {${body}\n}`);
  }
  return out.join('\n\n');
}

async function iconSets() {
  // Every icon on the site, drawn in every look, for the look switcher.
  const names = new Set([...iconCache.keys()].map((k) => k.split(':')[1]));
  for (const look of LOOKS) {
    const set = {};
    for (const n of names)
      set[n] = (await icon(n, look)).replace(/^<svg class="ic"/, '<svg class="ic"');
    write(join(DIST, 'assets', 'icons', `${look}.json`), JSON.stringify(set));
  }
}

function banners() {
  return Object.fromEntries(
    LOCALES.map((l) => [
      l.tag.toLowerCase(),
      { dir: l.dir, name: l.name, tag: l.tag, ...content[l.code].langBanner },
    ]),
  );
}

function demo() {
  const out = join(DIST, 'demo');
  if (!WITH_DEMO && existsSync(join(SITE, '.demo-cache'))) {
    cpSync(join(SITE, '.demo-cache'), out, { recursive: true });
    return;
  }
  execFileSync(
    'npx',
    [
      'vite',
      'build',
      '--base=./',
      '--mode',
      'demo',
      '--outDir',
      join(SITE, '.demo-cache'),
      '--emptyOutDir',
    ],
    {
      cwd: ROOT,
      stdio: 'inherit',
    },
  );
  cpSync(join(SITE, '.demo-cache'), out, { recursive: true });
}

const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

let FILM = { ready: false, chapters: [] };
const STAMP = Date.now().toString(36);

// ------------------------------------------------------------------ main

rmSync(DIST, { recursive: true, force: true });
mkdirSync(DIST, { recursive: true });
if (hasMedia('film/film.json'))
  FILM = { ready: hasMedia('film/film.mp4'), ...read(join(mediaDir, 'film/film.json')) };

LANG_ICON = await icon('language');
for (const loc of LOCALES) {
  await home(loc);
  await guide(loc);
}
await notFound();
await iconSets();

const css = readFileSync(join(SITE, 'static/site.css'), 'utf8');
write(
  join(DIST, 'assets/site.css'),
  `${css}\n\n/* Look variables, from src/ui/styles/looks.css */\n${lookVars()}\n`,
);
const js = readFileSync(join(SITE, 'static/site.js'), 'utf8');
write(
  join(DIST, 'assets/site.js'),
  js.replace('__BANNERS__', JSON.stringify(banners())).replace('__LOOKS__', JSON.stringify(LOOKS)),
);
cpSync(join(ROOT, 'public/fonts'), join(DIST, 'assets/fonts'), { recursive: true });
for (const f of readdirSync(join(SITE, 'static'))) {
  if (!/\.(css|js)$/.test(f))
    cpSync(join(SITE, 'static', f), join(DIST, 'assets', f), { recursive: true });
}
if (existsSync(mediaDir)) cpSync(mediaDir, join(DIST, 'media'), { recursive: true });
if (FILM.ready) {
  // Captions for the film in every language, from its cue times and each
  // language's film.cues.
  const stamp = (t) => {
    const ms = Math.round(t * 1000);
    const p = (n, w = 2) => String(n).padStart(w, '0');
    return `${p(Math.floor(ms / 3600000))}:${p(Math.floor(ms / 60000) % 60)}:${p(Math.floor(ms / 1000) % 60)}.${p(ms % 1000, 3)}`;
  };
  // Long cues are split into two balanced lines, so no player has to wrap
  // them (Chinese and Japanese have no spaces to wrap at).
  const twoLines = (text, cjk, wide) => {
    if (text.length <= (wide ? 20 : 52)) return text;
    const mid = text.length / 2;
    // The break nearest the middle, among places where `after` says one may go.
    const near = (after, within) => {
      let best = -1;
      for (let i = 2; i < text.length - 2; i++) {
        if (after(i) && (best < 0 || Math.abs(i - mid) < Math.abs(best - mid))) best = i;
      }
      return best >= 0 && Math.abs(best - mid) <= within ? best : -1;
    };
    let at = cjk
      ? near((i) => '、。，；：'.includes(text[i - 1]), text.length / 6)
      : near((i) => text[i] === ' ', text.length / 4);
    // In Japanese and Chinese, after a particle is the next best place.
    if (at < 0 && cjk) {
      at = near(
        (i) => 'をはがにでともの的和或'.includes(text[i - 1]) && text[i] !== ' ',
        text.length / 4,
      );
    }
    if (at < 0) at = Math.round(mid);
    return `${text.slice(0, at).trimEnd()}\n${text.slice(at).trimStart()}`;
  };
  for (const l of LOCALES) {
    const cjk = l.code === 'ja' || l.code === 'zh_CN';
    const wide = cjk || l.code === 'ko';
    const cues = FILM.cues
      .map(
        (q) =>
          `${stamp(q.start)} --> ${stamp(q.end)} line:82% size:92%\n${twoLines(content[l.code].film.cues[q.id], cjk, wide)}`,
      )
      .join('\n\n');
    write(join(DIST, 'media/film', `captions-${l.code}.vtt`), `WEBVTT\n\n${cues}\n`);
  }
}
write(join(DIST, '.nojekyll'), '');
demo();
await art.done();
console.log(`Built ${LOCALES.length * 2 + 1} pages into ${relative(ROOT, DIST)}`);
