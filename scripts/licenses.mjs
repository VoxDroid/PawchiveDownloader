// Writes src/features/about/licenses.txt, which About shows: every part that
// ships inside the app, with its license and copyright text. It fails on a part
// whose license is unknown or does not fit an app that is sold as builds.
// With --check it writes nothing and fails when the file is out of date.
//
// What is in it comes from what is used: the Rust crates that are linked in on
// any of the systems (cargo metadata), the npm packages whose code ends up in
// the pages (a build of them), the fonts in the tree and the Android libraries
// the Gradle files name.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';
import { expression } from './license-rules.mjs';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
const OUT = join(ROOT, 'src/features/about/licenses.txt');
const STANDARD = join(ROOT, 'scripts/licenses');

/** The systems the app is built for. */
const TARGETS = [
  'x86_64-pc-windows-msvc',
  'aarch64-apple-darwin',
  'x86_64-apple-darwin',
  'x86_64-unknown-linux-gnu',
  'aarch64-linux-android',
  'armv7-linux-androideabi',
  'i686-linux-android',
  'x86_64-linux-android',
];

const problems = [];
/** name, version, license, who, where and the texts that go with it */
const parts = [];

const read = (path) => readFileSync(path, 'utf8').replace(/\r\n?/g, '\n').trim();
const order = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/**
 * The license files of a folder that belong to the licenses `chosen`: where
 * two are offered and one is taken, the file of the other stays away.
 */
function textsIn(dir, chosen) {
  const files = readdirSync(dir, { withFileTypes: true })
    .filter(
      (f) => f.isFile() && /^(un)?licen[sc]e|^copying|^notice|^copyright|^authors/i.test(f.name),
    )
    .map((f) => f.name)
    .sort(order);
  const marks = [
    [/apache/i, 'Apache-2.0'],
    [/mit/i, 'MIT'],
    [/zlib/i, 'Zlib'],
    [/unlicense/i, 'Unlicense'],
    [/bsd/i, 'BSD'],
    [/boost|bsl/i, 'BSL-1.0'],
    [/lgpl|gpl/i, 'GPL'],
  ];
  const wanted = files.filter((name) => {
    const of = marks.find(([mark]) => mark.test(name.replace(/^(un)?licen[sc]e/i, '$1')));
    return !of || chosen.some((id) => id.startsWith(of[1]));
  });
  return wanted.filter((name) => !/^authors/i.test(name)).map((name) => read(join(dir, name)));
}

/** A part from a package: its own files, or the standard text of its license. */
function add({ name, version, license, dir, authors, source, file }) {
  const chosen = license ? expression(license) : null;
  if (!chosen) {
    problems.push(`${name} ${version}: the license "${license ?? 'none'}" is unknown or unfitting`);
    return;
  }
  let texts = textsIn(dir, chosen);
  if (file) texts.push(read(join(dir, file)));
  // A notice alone is not the license.
  if (!texts.some((t) => t.length > 600)) {
    for (const id of chosen) {
      const standard = join(STANDARD, `${id}.txt`);
      if (existsSync(standard)) texts.push(read(standard));
      else problems.push(`${name} ${version}: no text for ${id} (add scripts/licenses/${id}.txt)`);
    }
  }
  parts.push({ name, version, license: chosen.join(' and '), authors, source, texts });
}

// The Rust crates that are linked in: what the app needs to run, on any system.
// Tools that only run while building are not in it, nor are macros.
const crates = new Map();
for (const target of TARGETS) {
  const meta = JSON.parse(
    execFileSync(
      'cargo',
      [
        'metadata',
        '--format-version',
        '1',
        '--locked',
        '--filter-platform',
        target,
        '--manifest-path',
        join(ROOT, 'src-tauri/Cargo.toml'),
      ],
      { encoding: 'utf8', maxBuffer: 128 * 1024 * 1024 },
    ),
  );
  const packages = new Map(meta.packages.map((p) => [p.id, p]));
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const seen = new Set();
  const queue = [meta.resolve.root];
  while (queue.length) {
    const id = queue.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    const crate = packages.get(id);
    if (crate.targets.some((t) => t.kind.includes('proc-macro'))) continue;
    if (id !== meta.resolve.root) crates.set(id, crate);
    for (const dep of nodes.get(id).deps)
      if (dep.dep_kinds.some((k) => k.kind === null)) queue.push(dep.pkg);
  }
}
for (const c of crates.values()) {
  add({
    name: c.name,
    version: c.version,
    license: c.license,
    dir: dirname(c.manifest_path),
    authors: c.authors,
    source: c.repository ?? `https://crates.io/crates/${c.name}`,
    file: c.license ? null : c.license_file,
  });
}

// The npm packages whose code is in the pages.
const built = [await build({ root: ROOT, logLevel: 'error', build: { write: false } })].flat();
// Small helpers the building tools put into the pages themselves.
const HELPERS = {
  'vite/': [
    'Vite (its loading helper)',
    'Copyright (c) 2019-present, VoidZero Inc. and Vite contributors',
  ],
  'rolldown/': [
    'Rolldown (its helpers)',
    'Copyright (c) 2023-present VoidZero Inc. & Contributors',
  ],
  '@oxc-project+runtime': [
    'Oxc (its helpers)',
    'Copyright (c) 2024-present VoidZero Inc. & Contributors',
  ],
};
const packages = new Set();
const helpers = new Set();
for (const { output } of built) {
  for (const chunk of output) {
    for (const id of Object.keys(chunk.modules ?? {})) {
      const path = id.replaceAll('\\', '/').split('?')[0];
      const found = path.match(/^\0?(.*\/node_modules\/(?:@[^/]+\/)?[^/]+)\//);
      const helper = Object.keys(HELPERS).find((start) => path.startsWith(`\0${start}`));
      if (found) packages.add(found[1]);
      else if (helper) helpers.add(helper);
      else if (path.startsWith('\0') && !path.startsWith('\0svelte'))
        problems.push(`${path.slice(1)}: code in the pages whose maker nobody has looked up`);
    }
  }
}
for (const helper of helpers) {
  const [name, who] = HELPERS[helper];
  parts.push({
    name,
    version: '',
    license: 'MIT',
    authors: [who],
    source: 'https://voidzero.dev',
    texts: [read(join(STANDARD, 'MIT.txt'))],
  });
}
for (const dir of packages) {
  const p = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  add({
    name: p.name,
    version: p.version,
    license: p.license,
    dir,
    authors: [p.author?.name ?? p.author].filter(Boolean),
    source: `https://www.npmjs.com/package/${p.name}`,
  });
}

// The Android libraries, as the Gradle files of the app and of its crates name
// them. They bring further ones of the same makers, under the same license.
const ANDROID = {
  'androidx.': 'The Android Open Source Project',
  'com.google.android.material': 'The Android Open Source Project',
  'com.fasterxml.jackson.': 'FasterXML',
  'org.jetbrains.': 'JetBrains s.r.o. and contributors',
};
const gradles = [join(ROOT, 'src-tauri/gen/android/app/build.gradle.kts')];
for (const c of crates.values()) {
  const dir = dirname(c.manifest_path);
  for (const inside of ['android', 'mobile/android']) {
    const file = join(dir, inside, 'build.gradle.kts');
    if (existsSync(file)) gradles.push(file);
  }
}
const libraries = new Set(['org.jetbrains.kotlin:kotlin-stdlib']);
for (const file of gradles) {
  for (const [, library] of read(file).matchAll(/^\s*(?:implementation|api)\("([^"]+)"\)/gm))
    libraries.add(library.split(':').slice(0, 2).join(':'));
}
for (const library of libraries) {
  const maker = Object.entries(ANDROID).find(([group]) => library.startsWith(group))?.[1];
  if (!maker) problems.push(`${library}: an Android library whose license nobody has looked up`);
  else
    parts.push({
      name: library,
      version: '(Android app)',
      license: 'Apache-2.0',
      authors: [maker],
      source: 'https://maven.google.com or https://central.sonatype.com',
      texts: [read(join(STANDARD, 'Apache-2.0.txt'))],
    });
}

// The fonts. A new font file fails here until it has its line.
const FONTS = {
  'public/fonts': /^JetBrainsMonoNerdFont-\w+\.woff2$/,
  'src/ui/fonts': /^(cjk|thai|arabic|hebrew|devanagari)\.woff2$/,
};
for (const [folder, known] of Object.entries(FONTS)) {
  for (const name of readdirSync(join(ROOT, folder)))
    if (/\.(woff2?|ttf|otf|ttc)$/.test(name) && !known.test(name))
      problems.push(`${folder}/${name}: a font whose license nobody has looked up`);
}
const ofl = read(join(ROOT, 'public/fonts/OFL.txt'));
const font = (name, who, source) =>
  parts.push({ name, version: '', license: 'OFL-1.1', authors: [who], source, texts: [ofl] });
font(
  'JetBrains Mono (font, as shipped by Nerd Fonts)',
  'Copyright 2020 The JetBrains Mono Project Authors',
  'https://github.com/JetBrains/JetBrainsMono and https://github.com/ryanoasis/nerd-fonts',
);
font(
  'Noto Sans CJK (font, Linux app)',
  "Copyright 2014-2021 Adobe (http://www.adobe.com/), with Reserved Font Name 'Source'",
  'https://github.com/notofonts/noto-cjk',
);
font(
  'Noto Sans Thai, Arabic, Hebrew and Devanagari (fonts, Linux app)',
  'Copyright 2022 The Noto Project Authors',
  'https://github.com/notofonts',
);

// What no package list knows of.
const own = (part) => parts.push({ version: '', ...part });
own({
  name: 'SQLite (inside libsqlite3-sys)',
  license: 'public domain',
  authors: ['its authors, who put it in the public domain'],
  source: 'https://sqlite.org/copyright.html',
  texts: [],
});
own({
  name: 'Rust standard library',
  license: 'MIT',
  authors: ['The Rust Project contributors'],
  source: 'https://github.com/rust-lang/rust',
  texts: [read(join(STANDARD, 'MIT.txt'))],
});
own({
  name: 'Microsoft Edge WebView2 Loader (Windows app)',
  license: 'BSD-3-Clause',
  authors: ['Copyright (C) Microsoft Corporation. All rights reserved.'],
  source: 'https://www.nuget.org/packages/Microsoft.Web.WebView2',
  texts: [read(join(STANDARD, 'BSD-3-Clause.txt'))],
});

// The model of the AI tags is not inside: the app downloads it when asked to.
const list = read(join(ROOT, 'src-tauri/src/addons/list.rs'));
const model = list.match(/license: "([^"]+)"/)?.[1];
if (model !== 'Apache-2.0')
  problems.push(`the model of the AI tags: its license is now "${model}", look at it again`);
own({
  name: 'WD ViT tagger v3 (model of the AI tags, downloaded only when you ask)',
  license: 'Apache-2.0',
  authors: ['SmilingWolf'],
  source: 'https://huggingface.co/SmilingWolf/wd-vit-tagger-v3',
  texts: [read(join(STANDARD, 'Apache-2.0.txt'))],
});

if (problems.length) {
  console.error(`Licenses:\n  ${[...new Set(problems)].join('\n  ')}`);
  process.exit(1);
}

// One block per part, and every text once, under the number the parts name.
parts.sort(
  (a, b) => order(a.name.toLowerCase(), b.name.toLowerCase()) || order(a.version, b.version),
);
const texts = [];
const numbers = new Map();
const numberOf = (text) => {
  const same = text.replace(/\s+/g, ' ');
  if (!numbers.has(same)) numbers.set(same, texts.push(text));
  return numbers.get(same);
};
const blocks = parts.map((p) => {
  const ids = [...new Set(p.texts.map(numberOf))];
  return [
    `${p.name} ${p.version}`.trim(),
    `  License: ${p.license}${ids.length ? `, text ${ids.join(' and ')}` : ''}`,
    p.authors?.length ? `  By: ${p.authors.join(', ')}` : '',
    `  ${p.source}`,
  ]
    .filter(Boolean)
    .join('\n');
});
const line = '='.repeat(40);
const out = `Pawchive Downloader is made with the parts below. Each keeps its own license.
The app itself is under the MIT license, Copyright (c) 2026 VoxDroid.

The icons, the hand-drawn looks and the lists of words that decide which AI tags
are shown were made for this app. Those words are tag names of the model below.
Parts under the MPL are used unchanged: their source is at the address given.
The Android libraries named bring further ones along, mostly of the same makers,
under the Apache License 2.0.
The Linux AppImage also carries system libraries, such as WebKitGTK and GTK,
unchanged from the Linux it was built on. They are under the GNU LGPL and other
licenses, which that system documents.

${line}
THE PARTS
${line}

${blocks.join('\n\n')}

${line}
THE LICENSE TEXTS
${line}

${texts.map((text, i) => `--- Text ${i + 1} ---\n\n${text}`).join('\n\n')}
`;

if (process.argv.includes('--check')) {
  if (!existsSync(OUT) || read(OUT) !== out.trim()) {
    console.error('Licenses: the list is out of date. Run: node scripts/licenses.mjs');
    process.exit(1);
  }
} else writeFileSync(OUT, out);
console.log(`Licenses OK: ${parts.length} parts, ${texts.length} texts.`);
