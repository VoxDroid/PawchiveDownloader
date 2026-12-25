import { readFile } from 'node:fs/promises';
import type { Locator } from '@playwright/test';
import { expect, type Page } from './test';
import { calls } from './demo';

/** Opens a page of the app and waits until its heading is there. */
export async function open(page: Page, address: string, heading: string): Promise<void> {
  await page.goto(address);
  await expect(page.getByRole('heading', { level: 1, name: heading })).toBeVisible();
}

/** The message shown at the bottom of the window. */
export const toast = (page: Page, text: string | RegExp) =>
  page.locator('.toast', { hasText: text });

/** How often a command was called so far. */
export const times = async (page: Page, command: string) => (await calls(page, command)).length;

/** The arguments of the last call of a command. */
export const last = async (page: Page, command: string) => (await calls(page, command)).at(-1);

/** The name and the content of the file that `act` saves. */
export async function saved(
  page: Page,
  act: () => Promise<void>,
): Promise<{ name: string; text: string }> {
  const [download] = await Promise.all([page.waitForEvent('download'), act()]);
  return {
    name: download.suggestedFilename(),
    text: await readFile(await download.path(), 'utf8'),
  };
}

/** Records the web pages the app asks the browser to open, instead of opening them. */
export async function recordOpened(page: Page): Promise<() => Promise<string[]>> {
  await page.addInitScript(() => {
    const opened: string[] = [];
    Object.assign(window, { __opened: opened });
    window.open = (url) => {
      opened.push(String(url));
      return null;
    };
  });
  return () => page.evaluate(() => (window as unknown as { __opened: string[] }).__opened);
}

/** Two clicks before the page can redraw, faster than any button can grey out. */
export const clickTwice = (button: Locator) =>
  button.evaluate((el: HTMLElement) => {
    el.click();
    el.click();
  });

/**
 * How well the words or the icon of an element stand out from what is behind
 * them, as WCAG counts it (1 to 21). The browser mixes the colors, however
 * they are written.
 */
export const contrast = (element: Locator) =>
  element.evaluate((el) => {
    const pen = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
    const paint = (color: string) => {
      pen.fillStyle = color;
      pen.fillRect(0, 0, 1, 1);
    };
    const light = () => {
      const [r, g, b] = [...pen.getImageData(0, 0, 1, 1).data].slice(0, 3).map((v) => {
        const c = v / 255;
        return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    const behind: string[] = [];
    for (let up: Element | null = el; up; up = up.parentElement)
      behind.unshift(getComputedStyle(up).backgroundColor);
    paint('white');
    behind.forEach(paint);
    const back = light();
    paint(getComputedStyle(el).color);
    const front = light();
    return (Math.max(front, back) + 0.05) / (Math.min(front, back) + 0.05);
  });
