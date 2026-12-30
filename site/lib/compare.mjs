// The comparison table on the home page: a short pick from
// docs/COMPARISON.md, checked against each project's own pages and source code
// on the date below. Keep the two in step. y = yes, p = partly, n = neither the
// project's documentation nor its code showed it; anything else is shown as
// written.
export const CHECKED = '2026-12-31';

export const TOOLS = [
  { name: 'Pawchive Downloader', self: true },
  { name: 'whyamihere773', url: 'https://github.com/whyamihere773/Pawchive-Downloader' },
  { name: 'KToolBox', url: 'https://ktoolbox.readthedocs.io/' },
  { name: 'Yuvi9587 Pawchive', url: 'https://github.com/Yuvi9587/Pawchive-Downloader' },
  { name: 'Yuvi9587 Kemono', url: 'https://github.com/Yuvi9587/Kemono-Downloader' },
  { name: 'gallery-dl', url: 'https://codeberg.org/mikf/gallery-dl' },
];

// Row ids are keys of compare.rows in the content files.
export const ROWS = [
  ['kind', ['app', 'desktop', 'cliweb', 'desktop', 'desktop', 'cli']],
  ['download', ['6.7 MB', '392 MB', '44 MB', '18 + 131 MB', '15 + 120 MB', '23 MB']],
  ['price', ['paid', 'free', 'free', 'free', 'free', 'free']],
  ['release', ['2.7.0', '1.5.5', '1.1.0', '2.2.0', '10.01', '1.32.23']],
  ['kemonoCoomer', ['y', 'off', 'n', 'n', 'y', 'y']],
  ['resume', ['y', 'y', 'y', 'y', 'y', 'y']],
  ['sha', ['y', 'p', 'n', 'p', 'p', 'n']],
  ['outside', ['y', 'y', 'n', 'y', 'y', 'p']],
  ['creatorSearch', ['y', 'y', 'y', 'y', 'y', 'y']],
  ['watch', ['y', 'y', 'y', 'y', 'y', 'n']],
  ['zip', ['y', 'p', 'n', 'n', 'n', 'p']],
  ['polite', ['y', 'y', 'y', 'y', 'p', 'y']],
  ['retries', ['y', 'y', 'n', 'y', 'y', 'n']],
  ['gallery', ['y', 'y', 'n', 'n', 'n', 'n']],
  ['organize', ['y', 'y', 'p', 'n', 'n', 'n']],
  ['backup', ['y', 'p', 'n', 'n', 'n', 'n']],
  ['extension', ['y', 'n', 'n', 'n', 'n', 'n']],
  ['languages', ['15', '14', '7', '10', '10', '1']],
];
