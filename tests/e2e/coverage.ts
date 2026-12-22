import type { CoverageReportOptions } from 'monocart-coverage-reports';

/** Which code of the interface the UI tests have to run, and the report. */
export const coverage: CoverageReportOptions = {
  name: 'Interface',
  outputDir: 'coverage/ui',
  reports: [
    'console-summary',
    'lcovonly',
    'json-summary',
    ['json', { file: 'coverage-final.json' }],
  ],
  // The app's own code as the dev server sends it: no libraries, no styles.
  entryFilter: (entry) =>
    /\/src\/.+\.(svelte|ts)(\?t=\d+)?$/.test(entry.url) && !entry.url.includes('node_modules'),
  // Vite's maps name a file without its folder; the address it came from has it.
  sourcePath: (path, info) =>
    /[^/]*\/(src\/.+)$/.exec(info?.distFile ?? '')?.[1]?.replace(/[?-]t=\d+$/, '') ?? path,
  // The pages and components. What `pnpm test:coverage` covers is not here.
  sourceFilter: (path) =>
    /^src\/(features|ui\/components|ui\/layout|ui\/looks|App)/.test(path) &&
    !path.includes('generated'),
  cleanCache: false,
};
