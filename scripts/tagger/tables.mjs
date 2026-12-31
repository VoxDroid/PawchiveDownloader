// Writes src-tauri/src/addons/tags/tables.rs: which of the model's outputs may
// become a tag, and which are only read to decide that none may. The lists
// beside this script name them; this turns the names into output numbers.
//
// Usage: node scripts/tagger/tables.mjs <selected_tags.csv>
// The CSV is the one of SmilingWolf/wd-vit-tagger-v3 on Hugging Face.
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

const CSV_SHA256 = '298633d94d0031d2081c0893f29c82eab7f0df00b08483ba8f29d1e979441217';
const OUT = new URL('../../src-tauri/src/addons/tags/tables.rs', import.meta.url);

const csv = process.argv[2];
if (!csv) throw new Error('usage: node scripts/tagger/tables.mjs <selected_tags.csv>');
const bytes = readFileSync(csv);
if (createHash('sha256').update(bytes).digest('hex') !== CSV_SHA256)
  throw new Error('this is not the list of tags the model was made with');

// tag_id,name,category,count: a name may be quoted, none has a comma.
const rows = bytes
  .toString('utf8')
  .split(/\r?\n/)
  .slice(1)
  .filter(Boolean)
  .map((line) => {
    const name = line.slice(
      line.indexOf(',') + 1,
      line.lastIndexOf(',', line.lastIndexOf(',') - 1),
    );
    const category = Number(line.split(',').at(-2));
    return { name: name.replace(/^"|"$/g, '').replaceAll('""', '"'), category };
  });
const index = new Map(rows.map((row, at) => [row.name, at]));

/** Of the lists as they are read, so a table made from older ones is found. */
const made = createHash('sha256');

function list(file) {
  const text = readFileSync(new URL(file, import.meta.url), 'utf8').replaceAll('\r', '');
  made.update(`${file}\n${text}`);
  const names = text
    .split('\n')
    .filter((line) => !line.startsWith('#'))
    .flatMap((line) => line.split(/\s+/))
    .filter(Boolean);
  for (const name of names)
    if (!index.has(name)) throw new Error(`${file}: the model has no tag ${name}`);
  return [...new Set(names)].sort((a, b) => index.get(a) - index.get(b));
}

const allow = list('allow.txt');
const guards = { YOUNG: 'young.txt', UNHARMLESS: 'unharmless.txt', PHOTO: 'photo.txt' };

const id = (name) => name.replace(/[^a-z0-9]+/g, '_').replace(/^_|_$/g, '');
const ids = new Set(allow.map(id));
if (ids.size !== allow.length) throw new Error('two allowed tags have one id');

let out = `//! Written by scripts/tagger/tables.mjs from the lists beside it: change those.
`;
const all = new Set();
for (const [table, file] of Object.entries(guards)) {
  const names = list(file);
  names.forEach((name) => all.add(name));
  out += `\n/// ${file}\n#[rustfmt::skip]\npub(super) static ${table}: &[u16] = &[\n`;
  const numbers = names.map((name) => index.get(name));
  for (let at = 0; at < numbers.length; at += 14)
    out += `    ${numbers.slice(at, at + 14).join(', ')},\n`;
  out += '];\n';
}
for (const name of allow) {
  if (all.has(name)) throw new Error(`${name} is allowed and guarded`);
  if (rows[index.get(name)].category !== 0) throw new Error(`${name} is not a general tag`);
}
out += `
/// allow.txt: the only tags there can be, with the output each comes from.
#[rustfmt::skip]
pub(super) static TABLE: &[(u16, &str)] = &[
${allow.map((name) => `    (${index.get(name)}, "${id(name)}"),`).join('\n')}
];
`;
out += `
/// The lists this was made from (a test compares it with those that are there).
#[cfg(test)]
pub(super) const MADE_FROM: &str =
    "${made.digest('hex')}";
`;
writeFileSync(OUT, out);
console.log(`${allow.length} tags, ${all.size} guarded`);
