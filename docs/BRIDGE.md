# Extension bridge

Status: **implemented in the app (2.0.0)**, in `src-tauri/src/bridge.rs`, and
used by the [Pawchive Downloader browser extension](https://github.com/VoxDroid/PawchiveDownloader-BrowserExtension) in its
`src/lib/bridge.ts`. This describes how the extension hands downloads to the
desktop app, keeps the app's watchlist in step with its own, and hands it
favorites.

## Goal

With **Send downloads to the app** on in the extension's settings, its downloads
go to the app. The app then downloads with its own engine (resumable, no size
limits, keeps going when the browser closes). If the app is not running or not
paired, the extension falls back to downloading itself.

## Transport: a loopback HTTP server

The app listens on `127.0.0.1` only, on a fixed port with fallbacks
(`49517`, then `49518` and `49519`). Native messaging was considered and
rejected for the first version: it needs a manifest installed per browser and
per platform, and does not work for portable builds. A loopback server works
the same everywhere.

- The server is **off by default** and turned on in Settings > Browser
  extension.
- It accepts connections only from `127.0.0.1` and refuses every `Origin` that
  is not a browser extension's (`chrome-extension://`, `moz-extension://`,
  `safari-web-extension://`, `extension://`). A request without one does not come
  from a web page and is let in.
- Every request but `hello` and `pair` needs `Authorization: Bearer <token>`.
  Without one the app answers `401` before it reads what was sent.

## Pairing

1. Settings > Browser extension > **Pair a browser** shows a six-digit code
   for two minutes (it can be cancelled or renewed). Switching the connection
   off or on withdraws it. Five wrong codes withdraw
   it, so the million possible codes cannot be tried within those minutes by
   another extension or program; a new code starts a new count.
2. The extension's Settings page asks for the code and calls
   `POST /v1/pair { code, name }`. The name is `<browser>: <extension name>`,
   such as `Edge: Pawchive Downloader`; the app shows the browser's full name.
3. The app answers with a random 256-bit token, stores its hash with the
   extension's name, and lists the pairing in Settings, where it can be revoked.
   The Settings page notices the new pairing by itself.
4. While paired, the extension calls `GET /v1/hello` with its token once a
   minute. Authenticated calls record when the browser was last seen (at most
   every 30 seconds, as the popup asks every two), and the app shows a browser
   seen in the last two and a half minutes as connected. Pairings are changed
   one at a time, so a browser removed in Settings is not brought back by a
   call that read the list a moment before.
5. Unpairing in the extension calls `POST /v1/unpair`, so the app forgets the
   pairing too.

## API (v1)

All bodies are JSON. Errors use HTTP status codes with `{ "error": "<code>" }`.

| Method and path               | Body                                                                               | Answer                                                                                          |
| ----------------------------- | ---------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- |
| `GET /v1/hello`               |                                                                                    | `{ app, version, paired, proofs, features }` (no token needed; lets the extension find the app) |
| `POST /v1/pair`               | `{ code, name }`                                                                   | `{ token }`                                                                                     |
| `POST /v1/unpair`             |                                                                                    | `{ unpaired }` (removes the pairing the token belongs to)                                       |
| `POST /v1/jobs`               | a `JobRequest` (`posts`, `refs` or `creator`, as in `src-tauri/src/jobs/model.rs`) | `{ jobId, duplicate }`                                                                          |
| `GET /v1/jobs`                |                                                                                    | `JobSummary[]`                                                                                  |
| `POST /v1/jobs/{id}/{action}` |                                                                                    | `204` (`pause`, `resume`, `cancel`, `retry`, `redownload`)                                      |
| `POST /v1/watch`              | `{ service, creatorId, name, tag?, at? }`                                          | `{ added }`                                                                                     |
| `POST /v1/unwatch`            | `{ service, creatorId, tag?, at? }`                                                | `{ removed }`                                                                                   |
| `POST /v1/favorites`          | `{ favorites: [{ service, creatorId, postId, tag?, title }] }`                     | `{ added, skipped }`                                                                            |

`features` lists what the app can do that its version does not say: `unwatch`
(`POST /v1/unwatch`) and `favorites` (`POST /v1/favorites`). A missing or empty
list means neither, and unknown words are ignored. The extension acts on the
list only of the app it is paired with.

`POST /v1/unwatch` stops watching exactly what it names. Without `tag` that is
the entry for the whole creator, and entries for their tags stay; with `tag` it
is that entry only, the tag compared without regard to case. Downloaded files,
history and favorites are not touched. `{ removed: false }` means it was not
watched, or was put on the list after `at` (below). Neither is an error.

The extension asks nothing before it unwatches, so the app keeps the entry aside
for 30 days: watched again in that time, from the extension or in the app, it
comes back with its folder, filter, format, automatic download and new posts.
Removing a creator in the app itself keeps none of these. What is kept aside is
not part of a backup.

A change can wait in the extension until the app runs again, so `watch` and
`unwatch` take an optional `at`: when the person made the choice, in whole
milliseconds since 1970. What was chosen in the app after that counts:

- `unwatch` answers `{ removed: false }` and keeps the entry when it was put on
  the list after `at`: added, brought back, restored from a backup or moved from
  another site. One put there by `watch` counts from the `at` of that call.
- `watch` answers `{ added: false }` and adds nothing when the same creator or
  tag was taken off the list after `at`: removed or moved to another site in the
  app, or unwatched from an extension (then the `at` of that call counts).

For this the app notes which creator or tag was taken off and when, for 90 days,
as long as the extension keeps a waiting change. The note is not part of a
backup. Without `at`, or with one that lies in the future, neither call compares
anything.

`POST /v1/favorites` takes up to 500 entries. `postId: null` is a creator, and
`title` is their name; otherwise it is a post. A creator's entry with `tag` is a
favorite of the posts with that tag only (one over 200 characters is left out). Those that are not favorites yet
are added and counted in `added`; the ones there keep their title, note and
dates. An entry whose service or ids are not valid is left out and counted in
`skipped`, `title` is cut at 300 characters (an empty one becomes the id), and
more than 500 entries are refused (`413 too-many`) with none added.

The window shows a change to the watchlist or the favorites at once.

Since 2.5.0 the app proves itself. `GET /v1/hello?nonce=<32 to 128 hex
characters>` adds `proofs` to its answer, one for each paired browser:
`sha256("<nonce>:<port>:<sha256 of the token>")` as hex, with the port the app
listens on. Any program can listen on these ports, so the extension asks this
way without its token and sends the token only to the one that has its proof.
The port keeps a program on one port from passing the app's proof on from
another. Without a fitting nonce `proofs` is empty; older versions leave it out.

Whoever gets the pairing code can have the pairing. The app that shows a code
is running, so the extension asks all three ports first, and when more than one
answers as the app it sends the code to none. It remembers the port and version
only of an app it is paired with.

`JobRequest` already exists on both sides with the same shape, so the
extension can send exactly what its own engine would have run. Its
`options.downloadDir` is ignored: files from the browser always go to the
download folder in Settings, so a caller cannot write into another folder
(such as Startup).

Since 2.5.0 a `creator` request may carry a `tag`: only the posts with that
tag are downloaded. Older versions of the app ignore it and would take every
post, so check `version` in the answer of `GET /v1/hello` before sending one.

Since 2.5.0 `POST /v1/watch` takes a `tag` too, to follow only the posts with
it. Older versions ignore it and would follow every post of the creator.

Since 2.5.0 a post in a `posts` request may carry the video or page embedded in
it as `embed: { url, title }`; it is saved with the post's text and links.

Since 2.5.0 the `mode` of a request's `options` can also be `cbz` (each post as
a comic book file) or `links` (a text file with the addresses of the files, and
no files). Older versions refuse a request with a mode they do not know.

## Implementation notes

- Rust: a small `axum` server in `src-tauri/src/bridge.rs`, started and
  stopped by the core to follow the setting, calling the same `Engine` and
  `Watcher` methods as the Tauri commands.
- Besides the Origin check, the server requires a `Host` of `127.0.0.1` or
  `localhost`, with a numeric port if any (against DNS rebinding), and
  answers CORS preflights for extension origins only. A pairing code works
  once, and is withdrawn after five wrong tries.
- Links in a post's text, file addresses and thumbnail addresses are kept only
  when they point at a public `http` or `https` host, so a caller cannot make
  the app fetch something on this computer or the local network. A name is
  judged as it is written, not by the address it leads to.
- Bodies over 2 MB are refused (`413`). `POST /v1/watch` and `/v1/unwatch`
  take a `service` and `creatorId` of 1 to 100 characters (else
  `400 bad-creator`); a `tag` over 200 is refused (`400 bad-tag`). `watch`
  cuts `name` at 200. `favorites` checks ids the same way.
- The bridge is a desktop feature: the Android app never starts it, even
  with the setting on from a computer's backup.
- Tested end to end in `src-tauri/tests/engine.rs`
  (`a_paired_browser_extension_can_queue_downloads`). The test `ext_contract`
  there is the app's half of the extension's `tests/unit/bridge-contract.test.ts`:
  run both at once, with `BRIDGE_CONTRACT_DIR` set to the same empty folder.
- Rate limits are unaffected: jobs from the extension join the same queue and
  limiter.
- The extension keeps a "send to app" preference and shows the app's
  progress in its popup through `GET /v1/jobs`.
