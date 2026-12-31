import { describe, expect, it } from 'vitest';
import { describeError, describeFailure, describeUnshown } from '../../src/ui/state/errors';

describe('describeError', () => {
  it('turns backend codes into readable text', () => {
    expect(describeError('not-found')).toBe('The site does not have this page. Check the link.');
    expect(describeError('files-back')).toMatch(/there again/);
    expect(describeError('folder-unwritable: Access is denied. (os error 5)')).toMatch(
      /cannot be written to/,
    );
    expect(describeError('no connection')).toMatch(/waiting for the network/);
    expect(describeError('HTTP 404 (missing: a (1).png, b.png)')).toBe(
      'Not in the archive: a (1).png, b.png. Not on the server (HTTP 404)',
    );
    expect(describeError('got a web page instead of the file')).toMatch(/web page/);
    expect(describeError('the file does not match its checksum')).toMatch(/checksum/);
    // The exact texts of the Rust side (HostError::WrongKey, the 509 message).
    expect(describeError('the key in the Mega link does not open its files')).toMatch(
      /key in this Mega link/,
    );
    expect(describeError('the host gives this file only to a browser')).toMatch(/in your browser/);
    expect(
      describeError(
        "Mega's free transfer quota is used up for now; the download goes on when it resets, within a few hours",
      ),
    ).toMatch(/transfer limit/);
    expect(describeError('internal error (task 7 panicked)')).toMatch(/report it/);
    expect(describeError('timed out')).toMatch(/too long/);
    expect(describeError('unsupported')).not.toBe('unsupported');
    expect(describeError('the folder needs a password that the post does not give')).toMatch(
      /password/,
    );
  });

  it('says what an outside host would not give, in its own words', () => {
    for (const [code, text] of [
      ['the link needs a password', /locked with a password/],
      ['Google Drive did not show the folder: it is private or empty', /private or empty/],
      [
        'Google Drive does not give this file: it is not shared with everyone, or was downloaded too often today',
        /too often today/,
      ],
      [
        'Dropbox sent a page instead of the file: the link is gone or asks for a password',
        /asks for a password/,
      ],
      [
        'the shared folder has more than could be listed: not all of it was downloaded',
        /not all of it/,
      ],
      ['password-needed', /locked with a password/],
      ['password-wrong', /does not open the link/],
      ['link-gone', /gone or private/],
      ['unpack-busy', /already/],
      ['organizing', /being organized/],
      ['folder-missing', /cannot be reached/],
      ['too-many-passwords', /list is full/],
    ] as const)
      expect(describeError(code), code).toMatch(text);
  });

  it('knows every other code the Rust side sends', () => {
    for (const [code, text] of [
      ['storage-access', /cannot save files yet/],
      ['no-app', /No app on this device/],
      ['not-in-storage', /memory card/],
      ['too-large', /too big/],
      ['not-text', /not a text file/],
      ['file-type', /cannot be opened here/],
      ['could not connect', /Could not reach the server/],
      ['connection dropped', /interrupted/],
      ['the disk is full', /disk is full/],
      ['permission denied', /does not take files/],
      ["the site's media servers are not answering (n1.pawchive.pw)", /overloaded/],
    ] as const)
      expect(describeError(code), code).toMatch(text);
  });

  it('explains HTTP statuses', () => {
    expect(describeError('HTTP 404')).toBe('Not on the server (HTTP 404)');
    expect(describeError('HTTP 403')).toMatch(/denied/);
    expect(describeError('HTTP 429')).toMatch(/slow down/);
    expect(describeError('HTTP 502')).toMatch(/problem/);
    expect(describeError('HTTP 418')).toBe('The server answered HTTP 418');
  });

  it('keeps unknown messages and accepts errors of any kind', () => {
    expect(describeError('something new')).toBe('something new');
    expect(describeError(new Error('HTTP 404'))).toBe('Not on the server (HTTP 404)');
  });
});

describe('describeUnshown', () => {
  it('says the given words only when nothing is left, else the error', () => {
    expect(describeUnshown('missing', 'Gone.')).toBe('Gone.');
    expect(describeUnshown('no-app', 'Gone.')).toMatch(/No app on this device/);
  });
});

describe('describeFailure', () => {
  it('says the error of a file in plain words, whatever the file is called', () => {
    expect(describeFailure('a.png: timed out')).toMatch(/^a\.png: .*too long/);
    expect(describeFailure('Day 1: b.png: HTTP 404')).toMatch(/^Day 1: b\.png: .*HTTP 404/);
    expect(describeFailure('Day 1: b.png: something odd')).toBe('Day 1: b.png: something odd');
    expect(describeFailure('nothing to split')).toBe('nothing to split');
  });
});

describe('messages the Rust side sends as they are', () => {
  it('puts each of them in words', () => {
    // The exact texts of hosts/mega.rs, jobs/transfer.rs, jobs/engine.rs and
    // organize.rs.
    for (const [message, words] of [
      ['Mega is busy, try later', /Mega is busy right now/],
      ['access denied', /host did not allow/],
      ['Mega error -18', /Mega answered with error -18/],
      ['bad Mega key', /key in this Mega link/],
      ['the file from Mega is damaged (its check does not match)', /arrived damaged/],
      ['unexpected answer', /could not be understood/],
      ['unexpected answer from the site', /could not be understood/],
      ['resume refused, starting over', /from the start/],
      ['could not start', /could not be started/],
      ['no file of this post could be fetched', /None of the files/],
      ['changed or gone since the scan', /changed or is gone/],
      ['changed or gone since', /changed or is gone/],
      ['its name has characters that cannot be written down', /name has characters/],
      ['the undo log could not be written: disk full', /could not be noted/],
      ['the undo log could not be written', /could not be noted/],
      ['its drive or folder is not there now', /not there now/],
      ['no name free for the copy', /No free name/],
      ['the copy is incomplete', /copy was not complete/],
      ['not a file', /not a file/],
    ] as const) {
      expect(describeError(message), message).toMatch(words);
    }
    // What the app has no words for is shown as it is.
    expect(describeError('constructor')).toBe('constructor');
    expect(describeError('Mega error soon')).toBe('Mega error soon');
  });
});
