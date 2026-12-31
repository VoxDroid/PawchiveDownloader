# Privacy

Pawchive Downloader has no accounts, no analytics, no tracking and no
advertising. It does not send anything about you anywhere.

## What stays on your device

The app keeps what it remembers on your device, nearly all of it in its data
folder (Settings > Data > App data folder):

| What                                                                                                                            | Where                                             | Why                                                  |
| ------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------- | ---------------------------------------------------- |
| Settings                                                                                                                        | `library.db`                                      | Your choices                                         |
| Download queue                                                                                                                  | `library.db`                                      | So downloads survive a restart                       |
| History                                                                                                                         | `library.db`                                      | The History page; can be turned off and cleared      |
| Downloaded file hashes and post ids                                                                                             | `library.db`                                      | Skipping files you already have; can be cleared      |
| Which files of shared links were saved, and where                                                                               | `library.db`                                      | Fetching a shared folder once; can be cleared        |
| Archive passwords you keep                                                                                                      | `library.db`                                      | Tried on locked archives; see and remove in Settings |
| Watchlist and favorites                                                                                                         | `library.db`                                      | The pages of the same name                           |
| Activity log                                                                                                                    | `pawchive-downloader.log` in the app's log folder | Troubleshooting; at most about 10 MB                 |
| Recently opened links                                                                                                           | the interface's local storage                     | The start page                                       |
| How you left the window                                                                                                         | the interface's local storage                     | A folded menu, open options, the Library's order     |
| Posts you opened                                                                                                                | `library.db`                                      | Read markers in creator and listing views            |
| Creator lists of each site                                                                                                      | `creators*.json`                                  | Creator search; fetched at most once a day           |
| Browser extension pairings                                                                                                      | `library.db` (only a hash of each token)          | The browser extension bridge; can be removed         |
| Words of saved texts; title, day and tags of posts you downloaded; which pictures, videos and texts are in your ZIPs and comics | `words.db`                                        | The search and titles of the Library; can be cleared |
| Library thumbnails                                                                                                              | `thumbs` folder                                   | The Library page; safe to delete, made again         |
| The Library's list of files, with their names and titles                                                                        | `listing.json`                                    | To show the Library at once; can be cleared          |
| Pictures of creators whose files you have                                                                                       | `avatars` folder                                  | The Library shows them without asking a site         |
| Where videos and comics were left, volume and speed                                                                             | the interface's local storage                     | To go on there                                       |
| Add-ons you got (computers only)                                                                                                | `addons` folder (see below)                       | Only what you pressed Get for; deleted with Remove   |
| Tags the computer found in saved pictures                                                                                       | `aitags.db`                                       | The search of the Library; deleted with the add-on   |
| A library that could not be read                                                                                                | `library.db.damaged-<time>`                       | Kept in case it can be repaired; safe to delete      |

When the browser extension stops watching a creator or tag, its settings and new
posts are kept in `library.db`, so that watching it again within 30 days brings
them back. And when a creator or tag is taken off the watchlist, in the app or
from the extension, the app notes there which one and when, for 90 days, so that
an older change that waited in the extension does not put it back. The app
deletes both when their time is over.

The Library looks through your download folders on this device for images
and videos, and reads the texts the app saved with posts for its search; nothing about them leaves the device.

The optional add-on "AI tags for the Library" looks at your saved pictures on
your computer, and only there. No picture and no tag is sent anywhere. The
`addons` folder is in the app's local data folder for installed copies and in
the data folder for portable ones.

On Android the app's data folder is private to the app, and downloads go to
`Download/Pawchive` in the device's storage unless you choose another folder.
The notification shown while downloads run has only how far they are and
their speed; the ones for finished downloads name them unless private
notifications are on (Settings > Background and permissions).

Your downloads go to the folder you choose.

A backup or an exported settings file has everything in it as it is set, also
the address of a proxy with its password. A backup also says what you
downloaded and opened: post titles, file names and their folders under the
download folder. Keep it to yourself. The archive passwords you keep are in neither:
they are stored as they are in `library.db`, and never written to the log.

The history and backups hold the shared links you downloaded, with the key that
is part of them.

## Who the app talks to

- **Pawchive, Kemono and Coomer** (`pawchive.pw`, `kemono.cr`, `coomer.st`
  and their subdomains), only the ones you use: to read posts and creators
  and to download files. The app identifies itself as
  `PawchiveDownloader/<version>` with a contact address, as the sites ask of
  programs. Requests go through the proxy or Tor if you set one, and so do
  the pictures and videos shown in the app: the window itself is not allowed
  to reach any site. Connection help, only when you press it, asks each site
  for one small answer and looks for Tor and proxy programs on this computer.
- **"Where is this from?"**, only when you give it a file: the file is read on
  your device, and its SHA-256 (a fingerprint worked out from what is in it) is
  sent to Pawchive, Kemono and Coomer to ask which posts have it. The file and
  its name are never sent.
- **Add-on downloads** (`huggingface.co`, and the download servers it sends
  to), only after you press Get in Settings > Add-ons, and to finish that
  download. Through your proxy or Tor, if you set one. Nothing about you or
  your pictures is sent.
- **File hosts** (Mega, Google Drive, Dropbox, Pixeldrain, MediaFire, and the
  servers a post links a file on directly), only when you download a post's
  outside links or look at or download a shared link you paste. Mega keys stay on
  your computer: files are decrypted locally.
- **Your browser extension**, only if you turn on Settings > Browser
  extension: the app then listens on `127.0.0.1` (this computer only) for a
  paired extension. Web pages cannot use it.
- **The clipboard** is read only if you turn on copied links, and only on
  this computer.
- **GitHub** (`api.github.com`): at start and then about twice a day while the app
  runs, if "Check for updates" is on, and when you press "Check now" on the About page,
  to read the newest published release of the source repository.
- **Ko-fi and GitHub pages** open in your browser only when you click a link
  to them.

## Removing your data

Settings > Data lets you forget remembered files (the list, thumbnails,
creator pictures and the places you left videos and comics at go too) and clear the
thumbnails, and History lets you clear the history, and forget the files with it. Settings > Add-ons removes an add-on and the tags it found.
Uninstalling the app and deleting its folders removes everything it stored. Turn
off "Start when you sign in" first. The folders are named
`io.github.voxdroid.pawchivedownloader`: on Windows in `%APPDATA%` and
`%LOCALAPPDATA%`, on macOS in `~/Library/Application Support`, `~/Library/Logs`,
`~/Library/Caches` and `~/Library/WebKit`, on Linux in `~/.local/share`,
`~/.config` and `~/.cache`. A portable copy keeps everything in its own folder. On
Android uninstalling is enough. Your downloads stay.
