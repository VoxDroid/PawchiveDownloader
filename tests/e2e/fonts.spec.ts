import { expect, test } from './test';

const linux = (process.env.TAURI_ENV_PLATFORM ?? process.platform) === 'linux';

test('the Linux app has letters for Japanese, Korean and Chinese', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#app')).toBeVisible();
  const faces = await page.evaluate(async () => {
    const found = await document.fonts.load("500 16px 'PDL CJK'", 'かば한中');
    return found.map((f) => f.status);
  });
  expect(faces).toEqual(linux ? ['loaded'] : []);
  const font = await page.evaluate(
    () => getComputedStyle(document.querySelector('#app')!).fontFamily,
  );
  expect(font).toContain('PDL CJK');
});
