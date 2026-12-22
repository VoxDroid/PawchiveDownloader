import { test as base } from '@playwright/test';
import { CoverageReport } from 'monocart-coverage-reports';
import { coverage } from './coverage';

/**
 * Playwright's test, which also records which code of the interface ran when
 * COVERAGE is set (`pnpm test:e2e:coverage`).
 */
export const test = base.extend<{ recorded: void }>({
  recorded: [
    async ({ page }, use) => {
      if (!process.env.COVERAGE) return use();
      const start = () => page.coverage.startJSCoverage({ resetOnNavigation: false });
      const save = async () =>
        new CoverageReport(coverage).add(await page.coverage.stopJSCoverage());
      await start();
      // The browser forgets what ran on a page once another one loads.
      for (const name of ['goto', 'reload'] as const) {
        const load = page[name].bind(page) as (...args: unknown[]) => Promise<never>;
        page[name] = async (...args: unknown[]) => {
          await save();
          await start();
          return load(...args);
        };
      }
      await use();
      await save();
    },
    { auto: true },
  ],
});
export { expect, type Page } from '@playwright/test';
