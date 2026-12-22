import type { Page } from '@playwright/test';

type Answer = ({ value: unknown } | { patch: object } | { fail: unknown }) & {
  wait?: Promise<void>;
};
interface Demo {
  answers: Record<string, Answer>;
  calls: Array<[string, Record<string, unknown>]>;
  emit: (event: string, payload: unknown) => void;
  pick?: string;
}
type DemoWindow = { __demo: Demo };

/**
 * Answers a command of the demo backend differently from here on: a `value`,
 * a `patch` over the usual answer, or `fail` with the error the core would
 * send. Before `page.goto` it already
 * counts for the start of the app.
 */
export async function answer(page: Page, answers: Record<string, Answer>): Promise<void> {
  const set = (more: Record<string, Answer>) => {
    const w = window as unknown as DemoWindow;
    w.__demo ??= { answers: {} } as unknown as Demo;
    w.__demo.answers = { ...w.__demo.answers, ...more };
  };
  await page.addInitScript(set, answers);
  await page.evaluate(set, answers);
}

/**
 * As `answer` on the page there is, but it comes only once the returned
 * function is called, however long that takes.
 */
export async function late(page: Page, command: string, reply: Answer) {
  type Held = DemoWindow & { held?: Record<string, () => void> };
  await page.evaluate(
    ([name, more]) => {
      const w = window as unknown as Held;
      const wait = new Promise<void>((done) => ((w.held ??= {})[name] = done));
      (w.__demo.answers ??= {})[name] = { ...more, wait };
    },
    [command, reply] as const,
  );
  return () => page.evaluate((name) => (window as unknown as Held).held![name]!(), command);
}

/** Puts the demo's own answers back. */
export const usual = (page: Page, ...commands: string[]) =>
  page.evaluate((names) => {
    const { answers } = (window as unknown as DemoWindow).__demo;
    for (const name of names) delete answers[name];
  }, commands);

/** Sends an event as the core would. */
export const emit = (page: Page, event: string, payload: unknown) =>
  page.evaluate(([e, p]) => (window as unknown as DemoWindow).__demo.emit(e as string, p), [
    event,
    payload,
  ] as const);

/** What the next file or folder dialogs answer; null as if closed. */
export async function pick(page: Page, path: string | null): Promise<void> {
  await page.evaluate((p) => {
    const w = window as unknown as DemoWindow;
    if (p === null) delete w.__demo.pick;
    else w.__demo.pick = p;
  }, path);
}

/** The arguments of every call of a command so far. */
export const calls = (page: Page, command: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as DemoWindow).__demo.calls
        .filter(([c]) => c === name)
        .map(([, args]) => args),
    command,
  );

/** Opens a page from the menu, where most of them are under "More". */
export async function menu(page: Page, id: string): Promise<void> {
  const nav = page.getByRole('navigation').first();
  const link = nav.locator(`a[href="#${id}"]`);
  await nav.locator('a[href="#browse"]').waitFor();
  if (!(await link.isVisible())) await nav.locator('button.more').click();
  await link.click();
}
