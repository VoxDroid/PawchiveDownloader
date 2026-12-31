# Architecture

Pawchive Downloader is a [Tauri 2](https://tauri.app) app. A Rust core does
everything that touches the network or the disk; a Svelte 5 interface runs in
the system webview (WebView2 on Windows, WKWebView on macOS, WebKitGTK on
Linux, Android System WebView on Android) and talks to the core through typed commands and events.

```
 Svelte interface (src/)                   Rust core (src-tauri/src/)
 ------------------------                  --------------------------
 features/* pages      --- invoke ---->    commands.rs
 lib/api.ts            <--- events ----    app.rs (live updates, tray, notifications)
                                           core.rs  wires everything together
                                             |-- jobs/engine.rs   queue and scheduler
                                             |     |-- jobs/plan.rs      posts -> items
                                             |     |-- jobs/transfer.rs  resumable fetches
                                             |     `-- jobs/archive.rs   ZIP64 writer
                                             |-- pawchive/        API client, normalizing, relay links
                                             |-- hosts/           Mega, Drive, Dropbox, Pixeldrain, MediaFire
                                             |-- net/             HTTP client, limiter, speed limit, proxies,
                                             |                    pictures of the sites (pdl-site protocol)
                                             |-- naming/          templates, safe file names
                                             |-- store/           SQLite library
                                             |-- gallery.rs       the Library and the pdl-media protocol
                                             |-- listing.rs       the Library's listing kept, and its thumbnails
                                             |-- inside.rs        pictures in ZIPs and comics
                                             |-- words.rs         the words of saved posts
                                             |-- index.rs         words.db, for the Library's search
                                             |-- library.rs       statistics, missing-file check
                                             |-- organize.rs      Tools: organize or remember downloaded files, undo
                                             |-- health.rs        Tools: check saved files, repair damaged ones
                                             |-- moving.rs        Tools: move creators to another site
                                             |-- pdf/             Tools: PDFs of saved pictures
                                             |-- bridge.rs        the browser extension's local server
                                             |-- window.rs        the desktop window: size, layout changes
                                             |-- power.rs         keep awake, free space, sleep, shut down
                                             |-- watch.rs         watchlist scheduler
                                             |-- android.rs       Android shell (with Kotlin in gen/android/)
                                             |-- addons/          optional extras the user can get: AI tags (tags/)
                                             `-- updates.rs       version check
```

## The Rust core

**`pawchive/`** knows the site. `urls.rs` parses links and builds API, page,
file and thumbnail URLs; `client.rs` fetches JSON (Pawchive serves it only to
requests that send `Accept: text/css`) with retries; `normalize.rs` turns API
posts into one model, de-duplicating the main file, attachments and inline
images by content hash; `relay.rs` scrapes the temporary links that post pages
offer for preview-only files and for large videos and archives.

Facts this relies on, verified against the live site:

- Each file has its own media server (`n1` to `n4.pawchive.pw`); the full URL
  is `server + "/data" + path + "?f=" + name`.
- The file name in the path is the SHA-256 of the content, so downloads can be
  verified. Large videos and archives that the site keeps only for some weeks
  have no path, so there is no hash to check them against, and a `/d/` link
  gives the file only from its beginning.
- Media servers support HTTP Range requests, so downloads can be resumed.
- Listings (`/posts?o=`) page by 50 and leave out some attachments (marked
  `deferred`); the full post has them, so creator scans fetch full posts when
  the listing is incomplete or post text is wanted.

**`net/limiter.rs`** is the politeness policy, shared by every API request and download: at most
five transfers at once, at least one second between new requests, and a site
cooldown when Pawchive answers 429 (or 503 with Retry-After). The limits are for
all sites together, a cooldown is for the site that asked: the scheduler passes
over its files meanwhile. The turns of a site are handed
out first come, first served. It runs on tokio's clock, so its tests use paused
time instead of waiting.

**`jobs/`** is the download engine. A _job_ is what the user asked for (posts,
a list of post references, or a creator with filters); _items_ are the files,
texts and archives that make it up.

- `plan.rs` turns a post into items according to the job's options (mode,
  file types, templates, preview-only handling, duplicates). For an edited
  post it can plan an item that asks the site for older versions when its turn
  comes, and then plans the files and texts only those had.
- `engine.rs` owns the queue. A scheduler loop starts pending items in queue
  order up to the concurrency setting, files behind a temporary link first;
  each transfer runs in its own task and
  reports an outcome that `settle` applies: done, skipped, retry later (with a
  growing pause), fall back to the thumbnail, or failed. Creator jobs are
  _resolved_ in the background page by page, and their items are planned as
  each page arrives, so downloads start before the scan ends.
- `unicode_path.rs` (macOS only) finds the spelling a folder has on a share: over
  SMB, "が" can be listed as "か" and a mark, and a folder made with the other
  spelling fails. Links are followed only under the planned name.
- `transfer.rs` downloads into `<target>.part`, sends `Range` when a part file
  exists, verifies the checksum and renames the file into place. The target
  name is decided once and stored with the item, so a resumed download writes
  to the same file.
- `archive.rs` writes ZIP64 archives from files fetched into a staging folder
  (which also makes archive entries resumable). An archive that is there
  already is read first: only what it lacks is fetched, and it is written anew
  with what it has. An archive that lacks files is a failed item, so Retry
  completes it.
- `extract/` unpacks ZIP (the `zip` crate), 7z (`sevenz-rust2`) and RAR
  (`rars`), also split into parts, into a folder next to the archive. The
  libraries only read: every path is cleaned and every byte written by the app,
  into a folder of its own that moves into place once all of it is there.
  Nothing replaces a file or follows a link, and size, entries, memory and free
  space are bounded. `engine/unpacking.rs` runs it after a download, one archive
  at a time, and notes on the item why one is still packed; `unpack.rs` is the
  tool that unpacks by hand. Passwords the user keeps are in the database, apart
  from the settings, so no backup has them.

- Two jobs are never at the same post or file at the same time (unless they are
  to fetch again what is there): the second waits, and then finds it saved.

Progress is read from atomic counters, so transfers never lock the queue for
every chunk. The queue is saved to SQLite within two seconds after something
changed, at once after a press of a button, and on exit; anything that was
transferring when the app stopped goes back to
pending and resumes from its part file. A running job is saved whole the less
often the larger it is (about 1 GB an hour at most). Meanwhile each item that
comes to an end is noted by itself in the table `job_items`, and reading the
queue puts the two together, so a killed app forgets nothing it had saved.
When the disk is too full to save the queue, downloads wait (`Hold::Disk`).

Outside links are listed first (`hosts::list`) and their files fetched one by
one; a Mega folder is asked for a file's address only when its turn comes.
Every file saved is noted in the table `outside` by what its host calls it, so a
share under many posts is fetched once. The record never stands for a file that
is not there: it is looked for first, and a deleted one is fetched again. A name
noted for one file is never taken for another of the same share. A post's link is
also noted as a whole once it is through, with a mark of the filters or picks
that left files out, so that it is listed again only when they change; one that
cannot work (a wrong key, a closed folder) is noted the same way, some of them
for a day or a week only. What is noted then of files of that link that are not
there is dropped, so that a deleted file the link cannot give again does not
have it asked about for ever. Each link of a post is decided by itself, also
for a post that has no files of its own; files or a link asked for by hand are
always looked at. The backup carries both.

What is saved with the files of a post (its text, web page, metadata, links,
comments, outside links) is in the table `texts`, by post and not by path: a
download gets what is missing there and nothing twice, wherever a template or
Organize puts files. A post in `posts` without a row there was downloaded before
2.5.0 and counts as having all of them. A row goes when the last file of its post
is forgotten.

**`store/`** is one SQLite database, `library.db`: settings, the queue, the
history, the hashes of downloaded files and posts, the texts saved with them, the
watchlist and favorites. It runs in WAL mode, so a crash or a killed process leaves it
whole. A file SQLite cannot read (`NotADatabase` or `DatabaseCorrupt`
on opening), or not all of (`quick_check`), is renamed
`library.db.damaged-<time>` and a new library is started with the tables that can
still be read, with a notice in the window, and the setup screen when the settings
are lost; any other error
when opening stops the app as before, so a locked library is never set
aside. Settings that cannot be read are not taken for settings never made: after a
few tries the app starts without any connection (there may be a proxy) and
refuses to save settings over them.

**`store/carry.rs`** is for moving to another device. Files that are here already
are noted where they are (by Organize's "only remember them"), and a backup
carries the record of files, copies, downloaded posts, saved texts and read
marks. Both keep a record whose file is there, and a post counts as downloaded
only when none of the files recorded for it is missing. In a backup paths are relative to the
download folder, with `/`; what is restored is not trusted (no absolute path,
no `..`, no name a system refuses) and a file is taken only when it is there and as large as it was. Files that are gone
are not in the backup.
The rows are written as they are read from the database, and folders are read
once each, so a library of 200,000 files takes seconds.

**`gallery.rs`** is the Library: it groups the recorded files that are still
on disk into posts and creators (names from the history, else from the folder
names), and adds the images and videos a scan of the download folders finds
without a record, placed by the folder names the app writes
(`Site/Creator (service)/date Title [post id]/`) and matched to known
creators by name. It serves them to the window through the `pdl-media`
protocol (`app.rs` registers it). The protocol takes a content hash (recorded
files) or an id the last scan gave a found file (from its path, size and
time), never a path, so it can only hand out those files, and only images and
videos.
**`listing.rs`** keeps that listing. The window gets the one of the last time
from `listing.json` at once (`library_kept`), then asks for a new look
(`library_media`), which answers nothing when the listing did not change. After
downloads it names them, and only the folders they saved in are read again; the
rest of the last look, kept in memory, is used. Thumbnails of pictures that are
not listed any more are removed, unless a folder could not be reached. Pictures
of creators are saved in `avatars/` when a download or a look at the site brings
them and their files are here, so the Library asks no site.
**`inside.rs`** adds what is in archives: those the app made (their entries are
marked), those whose name ends with a post's id, and every CBZ. Pictures and
videos are stored in them as they are, so an entry is served as a piece of the
archive; one that somebody packed is unpacked in memory. What an archive holds
is remembered by its size and time, so only new ones are opened.
**`words.rs`** reads the texts saved with posts (`content.txt`, comments,
`post.json`, `ComicInfo.xml`) in the background, and the engine notes the title,
day and tags of each post it plans. A search goes through them with their letters
folded (any case, wide or narrow), which needs no word breaks and so works for
Japanese and Chinese, too. All of this is in `words.db` (**`index.rs`**), beside
the library and not in it: it can be made again (what the site gave when a post
is planned the next time), and the check of the library at
the start stays quick.
Videos are served in byte ranges (at most 4 MB per answer), so they start and
seek without being read whole. Thumbnails are made on first request with the
`image` crate (on Android by its own decoders, `Pictures.kt`), by up to half the processor's cores at a time (two to six),
and cached in `thumbs/`. The content
security policy allows `pdl-media:` and `pdl-site:` for `img-src` and
`media-src`, and no site.

**`net/remote.rs`** answers the `pdl-site` protocol: the window asks it for
the pictures and videos of the sites, and the core fetches them with the
app's own client, so they take the proxy or Tor like every other request. It
serves only images and videos of the three sites' hosts, and passes byte
ranges on so videos seek. `siteSrc()` in `src/lib/media.ts` makes the
addresses.

**`net/connection.rs`** is Connection help: it asks each site for one small
answer, sorts what comes back into a few plain problems, and looks for SOCKS
and HTTP proxies on the usual local ports (Tor, Tor Browser, common VPN
programs). While Tor or a proxy of your own is set, what it finds is not tried
on the sites. **`net/system_proxy.rs`** reads the proxy set in Windows, macOS
and a Linux desktop (`gsettings` on GNOME and its relatives, `kioslaverc` on
KDE). Android's is not read.

**`watch.rs`** checks followed creators on the interval from Settings, those
longest not looked at first and two at a time; the first good check of a creator
only records a baseline (also after checks that failed, so an outage does not
turn the whole first page into new posts). Whether a site added posts late is
asked once a day per creator. A check's requests give way to those of downloads
and pages, which leave it one turn in ten (`pawchive/client.rs`).

**`health.rs`** reads the files saved from the sites again and compares them
with their checksums, also inside archives. A file that differs is _changed_
when it was written to after it was saved, else _damaged_; only damaged ones
are set aside under another name and queued again. **`moving.rs`** matches
followed and starred creators with those of another site. **`pdf/`** writes
PDFs of saved pictures (`plan.ts` in the interface picks them, `picture.rs`
reads them, `writer.rs` lays out the pages); it only reads the sources.

**`bridge.rs`** is the browser extension's server on `127.0.0.1`, off until
turned on in Settings: extension origins and a loopback Host only, a pairing
code that works once and is withdrawn after five wrong tries, hashed tokens,
and downloads always into the folder from Settings. It also adds to and takes
from the watchlist (a change that waited in the browser gives way to a newer one
made here, and what it takes off is kept aside for 30 days) and adds favorites;
a `lists` event then makes the open pages read them again. See
[BRIDGE.md](BRIDGE.md).

**`addons/`** keeps the optional extras. The list is compiled in
(`list.rs`): each file is pinned by address, size and SHA-256. There is one, AI
tags, a model of 378 MB (WD ViT tagger v3, from huggingface.co), which is only
fetched after the user presses Get, with the app's own client (proxy, Tor,
speed limit) and the same resumable transfer as downloads (`get.rs`). Without
a connection it waits for one. A Get that failed stays failed until it is
pressed again; one cut off by closing the app goes on at the next start, for
the very same file. The state is not stored:
`mod.rs` reads it from the files (`addons/<id>/`, in the local app data folder,
or in the data folder of a portable app), from what runs and from the switches
in the library. Android has no add-ons. A build of the tests, or an app with a
test origin, never asks the address in the list.

**`addons/tags/`** puts simple tags on saved pictures with a model the user
fetched (WD ViT tagger v3, one ONNX file, pinned by its hash), worked out in
the app on a low-priority thread of its own. The calculation (`model.rs`) reads
the tensors at places compiled in by `scripts/tagger/offsets.mjs`, and
`filter.rs` is the one way from scores to tags: only the tags of
`scripts/tagger/allow.txt` can come out, and a picture gets none when in doubt
(signs of a young character together with anything not clearly harmless, a
photo, more than one frame, a very long or small picture). The lists are
turned into output numbers by `scripts/tagger/tables.mjs`; tests see that this
was done after a change, and pin everything that decides to the rules number.
The tags are kept in `aitags.db`, by the pictures' contents. A file that
changed is looked at again, and one whose drive is away keeps its tags. When
the model does not fit in memory or the tags cannot be saved, `worker.rs` says
so and tries again after a pause that grows up to about an hour.

**`app.rs`** is the desktop shell: the tray menu, close-to-tray, notifications
(translated into every language on the Rust side), taskbar progress and a
loop that pushes job summaries to the interface about four times a second
while anything changes. Every change of settings ends in its
`settings_changed`, which moves along the sign-in entry, the tray menu and the
size of the window's content. It also looks for a newer version about twice a
day while the app runs (`updates.rs`).

**`android.rs`** is the Android shell, with its Kotlin half in
`src-tauri/gen/android/app/src/main/java/.../`: `ShellPlugin` (a Tauri plugin
the Rust side calls) and `DownloadService`. The engine is the same as on the
desktop and writes with ordinary file paths, so the app asks for "All files
access" and saves to `Download/Pawchive`. While downloads run, a foreground
service shows their progress and keeps Android from stopping the app; the Rust
side drives it about once a second at most, only when something changed.
Files and folders open in other apps through a `FileProvider`, and the
system's file picker hands out `content://` addresses, which the export and
import commands read and write through the plugin. Shared links and opened
site links arrive as `RunEvent::Opened` and wait in `OpenedLinks` until the
interface asks for them.

Tauri ends the app when its window goes, which on Android is when the
activity is destroyed. So Back on the first page moves the app to the
background instead of finishing the activity, and the download service stops
with the task when the app is swiped away (the queue resumes on the next
start). The tray, the browser bridge, the clipboard watch and the power
actions are desktop only.

## The interface

`src/lib/api.ts` is the only place that calls the core's commands. In a plain browser it
loads `src/lib/mock.ts` instead, a demo backend with sample data, which is how
the Playwright tests and the README screenshots run.

`src/ui/` is the design system shared with the browser extension: theme
tokens, components and the icons, the app's own drawings on a 32 x 32 grid
(`src/ui/icons.ts`). `src/ui/logo.ts` recolors the one logo picture for each
theme and look. `src/ui/looks/` holds the hand-drawn looks: `sketch.ts` turns
those same icons into each look's marks (wobbly ink, pencil and hatching, two riso
inks, drafting lines, neon tubes, stickers), seeded by the icon's name so an
icon is drawn the same way every time, and `looks.ts` says how each look
draws icons and the waving cat, keeping the drawings in a cache. The page
styles are in `styles/looks.css`, CSS tokens set on `data-look`, and the
drawings take their colors from them; Standard (the default) is the plain
theme and accent. The font has no Japanese, Korean, Chinese, Thai, Arabic,
Hebrew or Devanagari; the system's does, except on some Linuxes, so
`vite.config.ts` adds them to the Linux app only (`src/ui/fonts/`, made by
`scripts/subset-cjk.py` and `scripts/subset-scripts.py`).
`src/features/` holds one folder per page. State lives in small rune stores in
`src/ui/state/`.

A layout (`src/lib/layout.ts`) is four settings: the side menu, the details
beside the posts, the download list along the bottom, and how posts are shown
(pictures, list or table). Simple, Standard, Power and Gallery are names for
four mixes of them, and nothing else depends on the layout: pages ask for the
parts, never for the name. A fresh install starts in Simple, and a library
from before layouts existed gets Standard, the arrangement it already had.
The window has no system frame; `WindowBar.svelte` draws the title bar and
`window.rs` sizes the window when the small one and the large one change
places, keeping it on the screen.

On Android, `html.android` is set and phones (narrower than 760 px) get the
`.phone` layout: a bottom bar with a More sheet instead of the sidebar, and
page styles in `max-width: 760px` media queries (a narrow desktop window gets
those, too). `device.svelte.ts` keeps what Android allows (files,
notifications, site links), refreshed when the app comes back to the front.
`setup.svelte.ts` decides whether the setup screen shows first: on a fresh
install (the core marks a new `library.db` as `setupPending`) it asks for the
language and then the download folder, or on Android the permissions; on
Android it also comes back while access to files is missing.

The Add-ons part of Settings follows the core's `addons` event:
`src/lib/addons.ts` says what each state shows. The tags an add-on finds in
pictures are ids, named by the `aiTag.*` messages, and `src/lib/tags.ts` turns
the words of a Library search into the ids they stand for. Android shows none
of it.

Translations are runtime dictionaries in `src/lib/i18n/locales/`, generated
from compact sources in `scripts/i18n-src/` (see
[TRANSLATING.md](TRANSLATING.md)).

## Testing

| Layer                          | Tool                           | Where                                   |
| ------------------------------ | ------------------------------ | --------------------------------------- |
| Rust units                     | `cargo test`                   | `#[cfg(test)]` modules next to the code |
| Engine end to end              | `cargo test` + wiremock        | `src-tauri/tests/engine.rs`             |
| Interface logic and components | Vitest + Testing Library       | `tests/unit/`                           |
| Interface flows                | Playwright on the demo backend | `tests/e2e/`                            |

Interface logic (`src/lib/`, `src/ui/state/`, `src/ui/actions/`) has to be
covered completely: `pnpm test:coverage` fails below 100% of lines, branches
and functions. `tests/unit/api.test.ts` checks that every command the
interface sends exists in the core and takes the arguments it is given.
`pnpm test:e2e:coverage` does the same for the pages and components with the
browser tests. What only happens inside the app is tested with Tauri's bridge
put in the page and the demo backend behind it (`inApp` in
`tests/e2e/demo.ts`). A place no browser can run would be listed in
`tests/e2e/uncovered.json` with the reason; there is none.

The Rust code has the same rule: `pnpm test:rust:coverage` fails when a line, a
function or a part of a line was never reached (it needs
`cargo install cargo-llvm-cov`). After the tests it builds the app with coverage
under an identifier of its own, starts it in portable mode and uses it over
WebView2's remote debugging (`scripts/rust-coverage-app.mjs`), so its start,
window and tray count too; the window shows for a few seconds. What cannot be
reached, such as putting the computer to sleep or an error only a failing disk
gives, is listed in `src-tauri/uncovered.json` with the reason. CI runs it on
Windows. Branches are not measured: that needs a nightly toolchain.

The integration tests run the real engine against a mock Pawchive: whole
creators, Range resume, rate limits, checksum failures, relay links, ZIP output,
pause, resume and cancel, and the watchlist.

## Builds and releases

CI (`.github/workflows/ci.yml`) lints, checks types and translations and runs the
Playwright tests on Linux, runs the unit and Rust tests on Windows, macOS and
Linux, and checks and builds the Android app. Installers and the Android APK are built in a separate private repository
that checks out a version tag of this one; those official builds are offered on Ko-fi and
report themselves as official (`PAWCHIVE_BUILD_CHANNEL=official` at build
time). Anyone can build the app from this repository.
