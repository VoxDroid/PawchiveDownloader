import { expect, test as base } from '@playwright/test';
import { CoverageReport } from 'monocart-coverage-reports';
import { coverage } from './coverage';

/**
 * Playwright's test, which also records which code of the interface ran when
 * COVERAGE is set (`pnpm test:e2e:coverage`), and which fails on an error
 * nobody caught, even when the page went on as if nothing had happened.
 */
export const test = base.extend<{ recorded: void; faultless: void }>({
  faultless: [
    async ({ page }, use) => {
      const faults: string[] = [];
      page.on('pageerror', (e) => {
        // (The browser's own remark that it will measure again: no fault.)
        if (!e.message.startsWith('ResizeObserver loop')) faults.push(e.stack ?? e.message);
      });
      await use();
      expect(faults).toEqual([]);
    },
    { auto: true },
  ],
  recorded: [
    async ({ page, baseURL }, use) => {
      if (!process.env.COVERAGE) return use();
      const start = () => page.coverage.startJSCoverage({ resetOnNavigation: false });
      const save = async () =>
        new CoverageReport(coverage).add(await page.coverage.stopJSCoverage());
      await start();
      // Another part of the same page (#settings): nothing loads. Starting
      // over there would lose the branches of what has run already.
      const stays = (to: unknown) => {
        const bare = (url: string) => url.split('#')[0];
        return (
          String(to).includes('#') && bare(new URL(String(to), baseURL).href) === bare(page.url())
        );
      };
      // The browser forgets what ran on a page once another one loads.
      for (const name of ['goto', 'reload'] as const) {
        const load = page[name].bind(page) as (...args: unknown[]) => Promise<never>;
        page[name] = async (...args: unknown[]) => {
          if (name === 'goto' && stays(args[0])) return load(...args);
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
export { expect };
export type { Page } from '@playwright/test';
