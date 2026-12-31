import { expect, test } from './test';

const linux = (process.env.TAURI_ENV_PLATFORM ?? process.platform) === 'linux';

test('the Linux app has letters for Japanese, Korean, Chinese, Thai and more', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#app')).toBeVisible();
  const faces = await page.evaluate(async () => {
    const found = await document.fonts.load("500 16px 'PDL CJK'", 'かば한中');
    return found.map((f) => f.status);
  });
  expect(faces).toEqual(linux ? ['loaded'] : []);
  // Thai is a language of the app; creators have names in the others, too.
  const others = await page.evaluate(async () => {
    const found = await document.fonts.load("500 16px 'PDL Scripts'", 'ไทย العربية עברית हिन्दी');
    return found.map((f) => f.status);
  });
  expect(others).toEqual(linux ? ['loaded', 'loaded', 'loaded', 'loaded'] : []);
  const font = await page.evaluate(
    () => getComputedStyle(document.querySelector('#app')!).fontFamily,
  );
  expect(font).toContain('PDL CJK');
  expect(font).toContain('PDL Scripts');
});
