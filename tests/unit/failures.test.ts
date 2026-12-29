import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { failureGroups, failureKind, HOST_WORDS } from '../../src/lib/failures';

describe('why files failed', () => {
  it('knows every message the app reports', () => {
    for (const [error, kind] of [
      ['HTTP 404', 'gone'],
      ['HTTP 410', 'gone'],
      ['HTTP 403', 'denied'],
      ['HTTP 401', 'denied'],
      ['got a web page instead of the file', 'denied'],
      ['HTTP 429', 'busy'],
      ['HTTP 503', 'busy'],
      ["the site's media servers are not answering (n1)", 'busy'],
      ['no connection', 'connection'],
      ['timed out', 'connection'],
      ['the file does not match its checksum', 'damaged'],
      ['the disk is full', 'full'],
      ['permission denied', 'folder'],
      ['folder-unwritable: C:\\', 'folder'],
      ["Mega's free transfer quota is used up; it resets", 'megaQuota'],
      ['the key in the Mega link does not open its files', 'megaKey'],
      ['the host gives this file only to a browser', 'onlyBrowser'],
      ['the link needs a password', 'password'],
      ['Google Drive did not show the folder: it is private or empty', 'drivePrivate'],
      [
        'Google Drive does not give this file: it is not shared with everyone, or was downloaded too often today',
        'driveRefused',
      ],
      [
        'Dropbox sent a page instead of the file: the link is gone or asks for a password',
        'dropboxPage',
      ],
      ['the shared folder has more than could be listed: not all of it was downloaded', 'cutShare'],
      ['HTTP 418', 'other'],
      ['no connection (missing: a (1).png, b.png)', 'connection'],
      ["the site's media servers are not answering (n1) (missing: a.png)", 'busy'],
      ['', 'other'],
    ])
      expect(failureKind(error!), error).toBe(kind);
  });

  it('counts the failed ones, the most frequent reason first', () => {
    const groups = failureGroups([
      { status: 'failed', error: 'HTTP 404' },
      { status: 'done', error: 'missing: a.png' },
      { status: 'failed', error: 'timed out' },
      { status: 'failed', error: 'no connection' },
      { status: 'failed' },
    ]);
    expect(groups.map((g) => [g.kind, g.count])).toEqual([
      ['connection', 2],
      ['gone', 1],
      ['other', 1],
    ]);
    expect(groups[0]!.error).toBe('timed out');
    expect(failureGroups([])).toEqual([]);
  });
});

describe('the words of outside hosts', () => {
  it('are the ones the Rust side sends', () => {
    const dir = 'src-tauri/src';
    // (A line that goes on in Rust is one string.)
    const rust = ['jobs/engine.rs', 'hosts/mod.rs']
      .map((f) => readFileSync(`${dir}/${f}`, 'utf8'))
      .join('\n')
      .replace(/\\\r?\n\s*/g, '');
    for (const words of Object.keys(HOST_WORDS)) expect(rust, words).toContain(words);
  });
});
