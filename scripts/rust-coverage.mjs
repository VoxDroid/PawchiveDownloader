// Runs the Rust tests, records which code they reach and fails when some was
// never reached. What cannot be is in src-tauri/uncovered.json, each with the
// reason: by the text of the line (`code`, or `around` that many lines from
// it), a whole `function`, or every place that is `only` this. An entry that is not needed any more fails, too. Tests
// themselves are not counted. Made for Windows, where every part that differs
// between systems but Android's has its tests.
//
// Usage: pnpm test:rust:coverage
// Needs cargo-llvm-cov (`cargo install cargo-llvm-cov`).
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync } from 'node:fs';
import { relative, sep } from 'node:path';

const OUT = 'coverage/rust.json';
mkdirSync('coverage', { recursive: true });
if (!process.argv.includes('--report')) {
  const args = ['llvm-cov', '--manifest-path', 'src-tauri/Cargo.toml', '--json', '--output-path'];
  const { status } = spawnSync('cargo', [...args, OUT], { stdio: 'inherit' });
  if (status !== 0) process.exit(status ?? 1);
}

const allowed = JSON.parse(readFileSync('src-tauri/uncovered.json', 'utf8'));
const used = new Set();
let missing = 0;

/** Whether a line is part of the function that starts with this text. */
function within(lines, start, line) {
  const first = lines.findIndex((text) => text.trim().startsWith(start));
  const indent = lines[first]?.match(/^ */)[0];
  const last = lines.findIndex((text, i) => i > first && text === `${indent}}`);
  return first >= 0 && line > first && line <= last + 1;
}

for (const { filename, segments } of JSON.parse(readFileSync(OUT, 'utf8')).data[0].files) {
  const file = relative('src-tauri', filename).split(sep).join('/');
  const lines = readFileSync(filename, 'utf8').split(/\r?\n/);
  const tests = lines.findIndex(
    (line, i) =>
      /^#\[cfg\((all\()?test\b/.test(line) &&
      /^(pub(\(crate\))? )?mod \w+ \{/.test(lines[i + 1] ?? ''),
  );
  const gaps = new Map();
  // A segment is where the count changes: line, column, count, has a count,
  // starts a region, is a gap between regions.
  segments.forEach(([line, column, count, counted, , gap], i) => {
    if (!counted || gap || count > 0 || (tests >= 0 && line > tests)) return;
    const [end, until] = segments[i + 1] ?? [line, column];
    const code = lines
      .slice(line - 1, end)
      .map((text, n, all) =>
        text.slice(n ? 0 : column - 1, n === all.length - 1 ? until - 1 : undefined),
      )
      .join('\n')
      .trim();
    // The end of a block that is always left before.
    if (/^[\s{}()[\];,]*$/.test(code)) return;
    const near = (n) => lines.slice(Math.max(0, line - 1 - n), line + n).join('\n');
    const known = allowed.find(
      (a) =>
        (!a.file || a.file === file) &&
        (!a.only || a.only === code) &&
        (a.function ? within(lines, a.function, line) : near(a.around ?? 0).includes(a.code ?? '')),
    );
    if (known) used.add(known);
    else if (!gaps.has(line))
      gaps.set(line, `${lines[line - 1].trim()}   <<${code.split('\n')[0]}>>`);
  });
  if (!gaps.size) continue;
  missing += gaps.size;
  console.log(`\n${file} (${gaps.size})`);
  for (const [line, code] of gaps) console.log(`  ${line} ${code.slice(0, 150)}`);
}

const stale = allowed.filter((a) => !used.has(a));
for (const a of stale)
  console.log(
    `\nNot needed in uncovered.json: ${a.file ?? 'any file'}: ${a.function ?? a.code ?? a.only}`,
  );
if (missing || stale.length) {
  console.log(`\n${missing} lines of the app are not covered completely.`);
  process.exit(1);
}
console.log(
  `\nEverything ran, except what src-tauri/uncovered.json names (${allowed.length} entries).`,
);
