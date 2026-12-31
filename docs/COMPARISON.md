# How Pawchive Downloader compares

A look at the other tools people use to download from Pawchive (and from
Kemono, the site Pawchive is based on), made in November 2026 from each
project's own documentation and releases, checked against their source code on
26 December 2026, and checked again on 31 December 2026 (versions and the newer
rows). "Not checked" means just that. It shows where Pawchive
Downloader stands, where others are ahead, and what it deliberately leaves out.

The tools:

- **Pawchive Downloader** (this app, 2.7.0): desktop app for Windows, macOS
  and Linux, and an Android app built from the same code.
- **[Pawchive-Downloader](https://github.com/whyamihere773/Pawchive-Downloader)**
  by whyamihere773: Python desktop app for Pawchive, Cum.st, Telegram and
  other hosts. Its README says Kemono and Coomer support is "turned off for
  now".
- **[KToolBox](https://ktoolbox.readthedocs.io/)**: command line tool with a
  web interface, a Python API and an MCP service.
- **[Pawchive-Downloader](https://github.com/Yuvi9587/Pawchive-Downloader)** by
  Yuvi9587: Python desktop app made only for Pawchive, started in November 2026.
  In the tables it is "Yuvi9587 Pawchive".
- **[Kemono-Downloader](https://github.com/Yuvi9587/Kemono-Downloader)** by
  Yuvi9587: Python desktop app for Kemono, Coomer, Pawchive and more, which also
  downloads from Mega, Google Drive, Dropbox and GoFile. In the tables it is
  "Yuvi9587 Kemono".
- **[gallery-dl](https://codeberg.org/mikf/gallery-dl)**: general command line
  downloader with a Pawchive extractor. Its development moved from GitHub to
  Codeberg.
- **[kumono](https://github.com/APT37/kumono)**: Rust command line tool. Its
  repository is now archived, so it gets no more updates and has left the
  tables.
- **[KemonoDownloader](https://github.com/KarlcxC/KemonoDownloader)** by KarlcxC:
  C# download tool for Pawchive and Kemono. It is not in the tables.
- **[Cyberdrop-DL](https://github.com/Cyberdrop-DL/cyberdrop-dl)**: command line
  bulk downloader for many sites, Pawchive among them. A broad tool like
  gallery-dl, so it is not in the tables.
- **[kemono-dl](https://github.com/AlphaSlayer1964/kemono-dl)**: small command
  line downloader that also supports Pawchive.
- **[CoomerDL](https://github.com/Emy69/CoomerDL)**: Windows app for Pawchive and
  several other sites, with a paid version that adds more.
- **[Kemonos](https://github.com/Helandy/Kemonos)**: Android app for Pawchive, Kemono,
  Coomer and cum.st, made mainly for browsing them, which can also download.
- **[Pawstash](https://github.com/pawstash/pawstash)**: app for Android and
  computers, made mainly for browsing the sites, which can also download.
- **[Pawchive File Ripper](https://openuserjs.org/scripts/Ementhia/Pawchive_File_Ripper)**:
  a userscript that zips one post in the browser.
- **[Pawchive Downloader for the browser](https://github.com/VoxDroid/PawchiveDownloader-BrowserExtension)**: this app's
  little sibling, an extension that works on the page you view and hands
  downloads to this app.

Legend: **Yes**, **Partly**, a short note, or **-** when neither the project's
documentation nor its code showed it (it may still exist).

## At a glance

Kemono has had no new posts since April 2026 and Coomer none since October
2025, and their file servers often do not answer. This holds for every program
that downloads from them.

Sizes are the Windows download of each project's latest release, checked on
2026-12-26. Star counts are left out: they change every day.

|                  | This app                                             | whyamihere773                      | KToolBox              | Yuvi9587 Pawchive                  | Yuvi9587 Kemono                         | gallery-dl          |
| ---------------- | ---------------------------------------------------- | ---------------------------------- | --------------------- | ---------------------------------- | --------------------------------------- | ------------------- |
| Kind             | Desktop and Android app                              | Desktop app                        | CLI and web UI        | Desktop app                        | Desktop app                             | CLI                 |
| Windows download | **8.0 MB** zip                                       | 392 MB zip                         | 44 MB zip             | 18 MB exe + 131 MB `_internal.rar` | 15 MB exe + 120 MB `_internal.rar`      | 23 MB exe, or pip   |
| Installers       | Setup, MSI, portable, DMG, AppImage, deb, rpm, APK   | Zip, tar.gz, Flatpak, Arch package | Zip per system, pip   | Exe and `_internal.rar`            | Exe and `_internal.rar`                 | pip, exe, Linux     |
| Systems          | Windows, macOS (universal), Linux, Android           | Windows, Linux                     | Windows, macOS, Linux | Windows (others from source)       | Windows                                 | Any with Python     |
| Built with       | Rust and Svelte (Tauri)                              | Python, PySide6 and QML            | Python and TypeScript | Python (Qt)                        | Python (Qt)                             | Python              |
| Sites            | Pawchive, Kemono, Coomer                             | Pawchive, Cum.st, Telegram, others | Pawchive              | Pawchive                           | Kemono, Coomer, Pawchive, Bunkr, others | Hundreds            |
| Latest release   | 2.7.0                                                | 1.5.5, 2026-12-18                  | 1.1.0, 2026-11-30     | 2.2.0, 2026-12-13                  | 10.01, 2026-10-12                       | 1.32.23, 2026-12-22 |
| License          | MIT                                                  | Source-available, non-commercial   | BSD-3-Clause          | MIT                                | MIT                                     | GPL-2.0             |
| Price            | Builds sold on Ko-fi; free to build yourself         | Free                               | Free                  | Free                               | Free                                    | Free                |
| Automated tests  | Over 1,500 (Rust and unit on 3 systems, UI on Linux) | Yes                                | Yes                   | -                                  | -                                       | Yes                 |

## Getting posts

| Feature                                                      | This app                                                     | whyamihere773                           | KToolBox              | Yuvi9587 Pawchive | Yuvi9587 Kemono | gallery-dl  |
| ------------------------------------------------------------ | ------------------------------------------------------------ | --------------------------------------- | --------------------- | ----------------- | --------------- | ----------- |
| Single posts, creators, site search                          | Yes                                                          | Yes                                     | Yes                   | Yes               | Yes             | Yes         |
| Paste, drop or import many links                             | Yes                                                          | Yes                                     | Several creators only | Yes               | Yes             | Yes         |
| Search creators by name                                      | Yes                                                          | Yes                                     | Yes                   | Yes               | Yes             | Yes         |
| Browse a post's files with thumbnails before downloading     | Yes                                                          | Yes                                     | Partly (web UI)       | Yes               | -               | -           |
| Image viewer while picking files                             | Yes                                                          | Yes                                     | Partly (web UI)       | Yes               | -               | -           |
| Linked accounts of a creator                                 | Shown                                                        | -                                       | Python API only       | -                 | -               | -           |
| Preview-only files (signed relay links)                      | Yes                                                          | Yes                                     | Yes                   | Yes               | -               | Yes         |
| Large videos and archives Pawchive keeps only for some weeks | Yes, not checksummed                                         | Yes                                     | Yes                   | Yes               | -               | Yes         |
| Comments                                                     | Yes                                                          | Yes                                     | Python API only       | Yes               | Yes             | Yes         |
| Announcements                                                | Yes                                                          | -                                       | Python API only       | -                 | -               | Kemono only |
| Creators' direct messages                                    | -                                                            | Yes                                     | -                     | -                 | -               | Kemono only |
| Older versions of edited posts                               | Yes                                                          | -                                       | Yes                   | Yes               | Yes             | Yes         |
| Shows what changed between versions of a post                | **Yes**                                                      | -                                       | -                     | -                 | -               | -           |
| Discord servers                                              | Yes, by channel                                              | -                                       | -                     | Yes               | Yes             | Kemono only |
| Outside links (Mega, Drive...) and passwords                 | Saved, listed, downloaded, also from comments                | Downloads them                          | Links saved           | Downloads them    | Downloads them  | Metadata    |
| Downloads from outside hosts                                 | Yes: Mega (decrypted), Drive, Dropbox, Pixeldrain, MediaFire | Yes: also OneDrive, Proton Drive, Bunkr | -                     | Yes               | Yes             | Some        |
| Pick files inside a shared folder before downloading         | Yes: Mega, Drive, Pixeldrain                                 | Yes                                     | -                     | -                 | -               | -           |
| Videos from embedded players (YouTube, Vimeo...)             | -                                                            | Yes                                     | -                     | -                 | -               | -           |

## Choosing what to download

| Feature                                         | This app                | whyamihere773          | KToolBox          | Yuvi9587 Pawchive | Yuvi9587 Kemono | gallery-dl        |
| ----------------------------------------------- | ----------------------- | ---------------------- | ----------------- | ----------------- | --------------- | ----------------- |
| File types by category                          | Yes                     | Yes                    | Yes               | Yes               | Yes             | Yes               |
| Exact extensions to keep or skip                | Yes                     | Partly                 | Yes               | -                 | Partly          | Yes               |
| Skip files by size                              | Yes                     | Yes                    | Yes               | Smallest only     | Smallest only   | Yes               |
| Keywords a post must have                       | Yes, any or all of them | Yes                    | Yes (title)       | Yes               | Yes             | Yes (expressions) |
| Words that skip a post or a file                | Yes                     | Yes                    | Yes               | Yes               | Yes             | Yes               |
| Regular expressions in filters                  | Yes                     | -                      | Yes               | -                 | -               | Yes               |
| Date range                                      | Yes                     | Yes                    | Yes               | Yes               | -               | Yes               |
| Newest N posts                                  | Yes                     | Ranges                 | Offset and length | Ranges            | Ranges          | Ranges            |
| Skip files already downloaded (by content hash) | Yes                     | Yes                    | Partly            | Yes               | Yes             | Archive file      |
| Remove words from names                         | Yes                     | Yes                    | -                 | Yes               | Yes             | Partly            |
| Name templates                                  | Yes, with live preview  | Yes, with live preview | Yes               | In manga mode     | In manga mode   | Yes               |

## Downloading

| Feature                                                    | This app             | whyamihere773           | KToolBox      | Yuvi9587 Pawchive   | Yuvi9587 Kemono     | gallery-dl      |
| ---------------------------------------------------------- | -------------------- | ----------------------- | ------------- | ------------------- | ------------------- | --------------- |
| Resume after pause, network loss or restart                | Yes                  | Yes                     | Yes           | Yes                 | Yes                 | Yes             |
| SHA-256 check of files from the sites                      | Yes                  | Partly                  | -             | Partly              | Partly              | -               |
| One ZIP per post (ZIP64, split parts)                      | Yes                  | By hand, in its gallery | -             | -                   | -                   | Post-processor  |
| Comic book files (CBZ) with title, artist and date         | **Yes**              | -                       | -             | -                   | -                   | CBZ, no details |
| Polite limits and 429 cooldowns                            | Yes                  | Yes                     | Yes           | Yes                 | Partly              | Yes             |
| Proxy and Tor                                              | Yes, with setup help | Yes                     | Yes           | Yes                 | Yes                 | Yes             |
| Speed limit                                                | Yes                  | Yes                     | -             | -                   | -                   | Yes             |
| Waits for the network instead of failing                   | Yes                  | -                       | -             | Partly              | -                   | -               |
| Waits instead of failing when the disk is full             | Yes                  | Yes                     | -             | -                   | -                   | -               |
| Download window (for example at night)                     | Yes                  | Yes                     | Cron plans    | -                   | -                   | -               |
| Keeps the computer awake                                   | Yes                  | Yes                     | -             | -                   | -                   | -               |
| Quit, sleep or shut down when done                         | Yes                  | Yes                     | -             | -                   | Yes                 | -               |
| Queue with pause, reorder and retry per file               | Yes                  | Partly                  | Yes           | Yes                 | -                   | -               |
| Retry all failed, export failed list                       | Yes                  | Yes                     | Rerun         | Yes                 | Yes                 | Partly          |
| Notices dead media servers, falls back to thumbnails       | Yes                  | Partly                  | -             | Tries other hosts   | -                   | -               |
| Unpacks ZIP, 7z and RAR archives with the post's passwords | Yes                  | Yes (zip, rar, 7z)      | -             | -                   | -                   | -               |
| Retries failed files later by itself                       | Yes                  | Yes                     | -             | At the end of a run | At the end of a run | -               |
| Temporary files first, before they expire                  | Yes                  | Yes                     | -             | -                   | -                   | -               |
| File dates set to the post's date                          | Yes                  | Yes                     | Server's date | -                   | -                   | Yes             |

## Keeping up and looking back

| Feature                                                  | This app                | whyamihere773                   | KToolBox               | Yuvi9587 Pawchive   | Yuvi9587 Kemono     | gallery-dl        |
| -------------------------------------------------------- | ----------------------- | ------------------------------- | ---------------------- | ------------------- | ------------------- | ----------------- |
| Watchlist with new-post badges and notifications         | Yes                     | Yes                             | Sync plans             | Auto-sync list      | Auto-sync list      | -                 |
| Download new posts automatically                         | Yes                     | Yes                             | Yes                    | Yes, when idle      | Yes, when idle      | -                 |
| Per-creator folder, mode and filters                     | Yes                     | Yes                             | Per plan               | Yes                 | Yes                 | -                 |
| Favorites with notes                                     | Yes                     | Partly                          | Creator list, no notes | Partly              | Account favorites   | Account favorites |
| History with download again and CSV                      | Yes                     | Partly                          | Partly                 | Partly              | Partly              | -                 |
| Statistics                                               | Yes                     | Yes                             | Overview               | -                   | -                   | -                 |
| Offline gallery of downloaded pictures and videos        | Yes                     | Yes                             | -                      | -                   | -                   | -                 |
| Delete files from inside the gallery                     | -                       | Yes                             | -                      | -                   | -                   | -                 |
| Star or rate single files                                | -                       | Yes                             | -                      | -                   | -                   | -                 |
| Find duplicate or look-alike pictures                    | -                       | Yes                             | -                      | Groups look-alikes  | Groups look-alikes  | -                 |
| Tags or sorts pictures with AI on your computer          | Simple tags (computers) | Character names (extra install) | -                      | Characters and tags | Characters and tags | -                 |
| Find deleted or moved files and get them back            | Yes                     | Yes                             | -                      | Moved files         | Moved files         | -                 |
| Finds files the disk damaged, and gets them back         | **Yes**                 | Empty files                     | -                      | -                   | -                   | -                 |
| Make a PDF of saved pictures                             | **Yes**                 | -                               | -                      | Text only           | Text only           | -                 |
| Sort files you already have, also from other downloaders | Yes                     | Yes                             | Partly                 | -                   | -                   | -                 |
| Crash-safe queue                                         | Yes                     | Yes                             | Yes                    | Yes                 | Yes                 | -                 |
| Read markers on posts                                    | **Yes**                 | -                               | -                      | -                   | -                   | -                 |
| Portable mode, full backup and restore                   | **Yes**                 | Partly (portable)               | -                      | -                   | -                   | -                 |
| Browser extension hands downloads to the app             | **Yes**                 | -                               | -                      | -                   | -                   | -                 |

## The app itself

| Feature                                  | This app                           | whyamihere773      | KToolBox              | Yuvi9587 Pawchive            | Yuvi9587 Kemono | gallery-dl |
| ---------------------------------------- | ---------------------------------- | ------------------ | --------------------- | ---------------------------- | --------------- | ---------- |
| Tray, start at sign-in, taskbar progress | Yes                                | -                  | -                     | Tray only                    | Tray only       | -          |
| Languages                                | 15                                 | 14                 | 7                     | 10 (some screens in English) | 10              | English    |
| Themes                                   | 11, accents and 6 hand-drawn looks | High contrast mode | Light, dark, accents  | Light and dark               | Light and dark  | n/a        |
| Window layouts to choose from            | 4                                  | -                  | -                     | -                            | -               | n/a        |
| Blur to keep the screen private          | Yes                                | Yes, with PIN lock | Partly                | -                            | -               | n/a        |
| Command line, for scripts                | -                                  | -                  | Yes, plus API and MCP | -                            | -               | Yes        |
| Searchable help inside the app           | Yes                                | Yes                | Docs site             | Guide                        | Guide           | Docs site  |

## On Android

Two apps made mainly for browsing the sites, from their own pages and releases.

| Feature                                | This app                                     | Kemonos                          | Pawstash                         |
| -------------------------------------- | -------------------------------------------- | -------------------------------- | -------------------------------- |
| Made mainly for                        | Downloading                                  | Browsing                         | Browsing                         |
| Sites                                  | Pawchive, Kemono, Coomer                     | Pawchive, Kemono, Coomer, cum.st | Pawchive, Kemono, Coomer, cum.st |
| Latest release                         | 2.7.0                                        | 1.20, 2026-12-23                 | 26.11.1, 2026-11-09              |
| Price                                  | Builds sold on Ko-fi; free to build yourself | Free                             | Free                             |
| License                                | MIT                                          | MIT                              | GPL-3.0                          |
| Also runs on computers                 | Yes                                          | -                                | Yes                              |
| Sign in with your site account         | -                                            | Yes                              | Not checked                      |
| Keeps devices in step (encrypted sync) | -                                            | Not checked                      | Yes                              |

## Left out on purpose

- **Converting images and tagging audio.** These change your files; dedicated
  tools do them better.
- **Naming characters or people in pictures.** The optional AI tags add-on
  only describes harmless things, such as hair color or scenery. It runs on
  your computer and gives no names, no ratings, and nothing about sex, body
  shape or age.
- **Hosts that need an account or a captcha** (Bunkr and similar). Their
  links are still listed and saved to `links.txt`.
- **Signing in.** Everything the app does works without an account, and no
  password or cookie ever has to be handed to it.
