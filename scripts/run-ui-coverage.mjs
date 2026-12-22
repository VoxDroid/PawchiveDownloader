// Runs the UI tests and records which code of the interface they reach, then
// writes the report to coverage/ui. Extra arguments go to Playwright.
import { spawnSync } from 'node:child_process';
import { rmSync } from 'node:fs';

rmSync('coverage/ui', { recursive: true, force: true });
const run = (command, args) =>
  spawnSync(command, args, {
    stdio: 'inherit',
    shell: process.platform === 'win32',
    env: { ...process.env, COVERAGE: '1' },
  }).status ?? 1;
const tests = run('pnpm', ['exec', 'playwright', 'test', ...process.argv.slice(2)]);
process.exit(tests || run('node', ['scripts/ui-coverage.mjs', '--gaps']));
