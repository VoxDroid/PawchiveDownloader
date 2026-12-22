// Puts together what the UI tests recorded (`pnpm test:e2e:coverage`) and
// says which parts of the interface never ran. `--gaps` lists them.
import { readFileSync } from 'node:fs';
import { CoverageReport } from 'monocart-coverage-reports';
import { coverage } from '../tests/e2e/coverage.ts';

const results = await new CoverageReport(coverage).generate();
if (!results) throw new Error('Nothing recorded. Run the UI tests with COVERAGE=1 first.');

if (process.argv.includes('--gaps')) {
  const files = JSON.parse(readFileSync(`${coverage.outputDir}/coverage-final.json`, 'utf8'));
  for (const [file, c] of Object.entries(files)) {
    let lines = [];
    try {
      lines = readFileSync(file, 'utf8').split('\n');
    } catch {
      // Shown without the code.
    }
    const gaps = [];
    const note = (kind, line) => gaps.push([line, kind, (lines[line - 1] ?? '').trim().slice(0, 100)]);
    for (const [id, n] of Object.entries(c.f)) if (!n) note('function', c.fnMap[id].loc.start.line);
    for (const [id, all] of Object.entries(c.b))
      all.forEach((n, i) => {
        if (!n) note('branch', c.branchMap[id].locations[i].start.line ?? c.branchMap[id].loc.start.line);
      });
    for (const [id, n] of Object.entries(c.s)) if (!n) note('line', c.statementMap[id].start.line);
    if (!gaps.length) continue;
    console.log(`\n${file} (${gaps.length})`);
    const seen = new Set();
    for (const [line, kind, code] of gaps.sort((a, b) => a[0] - b[0])) {
      if (seen.has(line)) continue;
      seen.add(line);
      console.log(`  ${line} ${kind}: ${code}`);
    }
  }
}
