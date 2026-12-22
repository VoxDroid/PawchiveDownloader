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
      await page.coverage.startJSCoverage({ resetOnNavigation: false });
      await use();
      await new CoverageReport(coverage).add(await page.coverage.stopJSCoverage());
    },
    { auto: true },
  ],
});
export { expect, type Page } from '@playwright/test';
