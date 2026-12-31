// Which licenses fit an app whose source is MIT and whose builds are sold, and
// how to read a license expression of a package. Its own file, so a test can
// reach it.

/** Permissive ones, the font license, and the MPL (unchanged parts only). */
export const FITTING = [
  'MIT',
  'MIT-0',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'ISC',
  '0BSD',
  'Zlib',
  'Unicode-3.0',
  'CC0-1.0',
  'Unlicense',
  'BSL-1.0',
  'bzip2-1.0.6',
  'CDLA-Permissive-2.0',
  'MPL-2.0',
  'OFL-1.1',
];

/**
 * The licenses that are taken for an expression such as "MIT OR Apache-2.0",
 * or nothing when it cannot be met. Of a choice the first fitting of FITTING is
 * taken; of an "AND" all of them.
 */
export function expression(text) {
  const words = text.replaceAll('/', ' OR ').match(/\(|\)|[^\s()]+/g) ?? [];
  let at = 0;
  const rank = (ids) => Math.max(...ids.map((id) => FITTING.indexOf(id)));
  function choice() {
    let best = all();
    while (words[at] === 'OR') {
      at++;
      const other = all();
      if (other && (!best || rank(other) < rank(best))) best = other;
    }
    return best;
  }
  function all() {
    let found = one();
    while (words[at] === 'AND') {
      at++;
      const more = one();
      found = found && more ? [...new Set([...found, ...more])] : null;
    }
    return found;
  }
  function one() {
    const word = words[at++];
    if (word === '(') {
      const inside = choice();
      at++;
      return inside;
    }
    // An exception only allows more.
    if (words[at] === 'WITH') at += 2;
    return FITTING.includes(word) ? [word] : null;
  }
  const found = choice();
  return at === words.length ? found : null;
}
