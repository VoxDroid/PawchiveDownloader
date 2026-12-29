import { hasMessage, TAG_IDS, translate } from './i18n';
import type { Locale } from './types';

/**
 * The tags the computer finds in pictures are ids; their names are the
 * `aiTag.<id>` messages. This turns ids into names, and the words of a search
 * into the ids they stand for.
 */

/** The names of the tags, in their order; an id with no name is left out. */
export function tagNames(ids: readonly string[], locale: Locale): string[] {
  return ids
    .filter((id) => hasMessage(`aiTag.${id}`))
    .map((id) => translate(locale, `aiTag.${id}`));
}

/** As the Library compares words: any case, and wide and narrow letters alike. */
export const fold = (text: string) => text.normalize('NFKC').toLowerCase();

/** Written without spaces between words: one letter can be a word. */
const DENSE = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}]/u;
/** One syllable can be a word here, too, though words are spaced. */
const SHORT = /[\p{Script=Hangul}]/u;

/** Whether a word of a search stands for a tag of this name. */
function stands(word: string, name: string): boolean {
  const dense = DENSE.test(word);
  if (word.length < 2 && !dense && !SHORT.test(word)) return false;
  if (dense || word.length >= 4) return name.includes(word);
  return (
    name.startsWith(word) || name.split(/[^\p{L}\p{M}\p{N}]+/u).some((p) => p.startsWith(word))
  );
}

/**
 * The tag ids each word of a search stands for, by name in the language on
 * show or in English. Neighbouring words that are a tag's whole name stand for
 * that tag alone, so that "blue hair" is not also blue eyes and brown hair.
 * Words that stand for none are left out.
 */
export function tagWords(
  words: readonly string[],
  locale: Locale,
  ids: readonly string[] = TAG_IDS,
): Record<string, string[]> {
  const names = ids.map((id) => ({
    id,
    both: [fold(translate(locale, `aiTag.${id}`)), fold(translate('en', `aiTag.${id}`))],
  }));
  const whole = new Map<string, string[]>();
  for (const { id, both } of names) {
    for (const name of new Set(both)) whole.set(name, [...(whole.get(name) ?? []), id]);
  }
  const found = new Map<string, Set<string>>();
  const add = (word: string, more: string[]) => {
    if (more.length) found.set(word, new Set([...(found.get(word) ?? []), ...more]));
  };
  for (let at = 0; at < words.length;) {
    let end = words.length;
    let exact: string[] | undefined;
    for (; end > at + 1; end -= 1) {
      exact = whole.get(words.slice(at, end).join(' '));
      if (exact) break;
    }
    if (exact) {
      for (const word of words.slice(at, end)) add(word, exact);
      at = end;
      continue;
    }
    const word = words[at]!;
    add(
      word,
      names.filter(({ both }) => both.some((name) => stands(word, name))).map((n) => n.id),
    );
    at += 1;
  }
  return Object.fromEntries([...found].map(([word, set]) => [word, [...set]]));
}
