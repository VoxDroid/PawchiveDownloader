# Changelog

All notable changes to Pawchive Downloader. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [2.7.0] - 2026-12-31

### Added

- **A faster watchlist**: a check needs fewer requests (whether a site added
  posts late is asked once a day per creator) and looks at two creators at a
  time, still never more than one new request a second. Downloads and the pages
  you open go first, and checking one creator does not wait for a check of all.
- On the watchlist: download all new posts or mark them all seen, pick single new
  posts, keep a creator to some kinds of files, and show the posts from a day on
  as new again.
- **Hide creators** from the creator search, recent posts and post searches.
  Settings lists them to bring them back.
- The creator search looks through all three sites at once, showing what it has
  while other lists are still fetched. It loads more than the first 120, and
  watches, stars or hides creators from the results. Post pages and Favorites have
  these buttons too.
- A star on a tag's page keeps only that tag. Exported favorites keep their notes.
- Recent posts and site searches can be filtered like a creator's posts, and a
  search can load all its results.
- A click on the new-posts notification opens the watchlist (computers; on Windows
  while the notification is on screen).
- **The Library keeps its list.** It is there at once when you come back, also after
  a restart, while the app looks at your folders behind it. After a download only
  the folders it saved in are read again.
- In the Library: jump to a month, sort by size, order the creators, search file
  names, watch a creator and check for new posts.
- **Show in Library** on finished downloads, History, Statistics, Favorites and
  creator pages.
- The viewer remembers the volume, mute and speed of videos, and goes on where a
  long video or a comic was left. J and L skip 10 seconds, Up and Down change the
  volume, M mutes.
- The slideshow can go faster or slower and shuffle.
- Settings shows how much room the Library's thumbnails take, and can clear them.
- **Choose the files of a shared folder.** Before a Mega, Google Drive or Pixeldrain
  folder is downloaded you can see its files and tick the ones you want, with their
  sizes where the host says them (Google Drive does not). In Downloads each file of a
  link can be followed, skipped or tried again. A Dropbox folder comes as one ZIP, so
  its files cannot be chosen.
- **Paste a shared link by itself.** A Mega, Google Drive, Dropbox, Pixeldrain,
  MediaFire or direct file link opens in Browse, and can be queued among many links.
- Mega links locked with a password are downloaded, with a password the post gives or
  one you type. The password is not saved. This is for Mega only: Dropbox and others
  ask for a password on their own page, so open those in your browser.
- "Notice copied links" also sees copied Mega, Google Drive, Dropbox, Pixeldrain and
  MediaFire links.
- **Add-ons: AI tags for the Library** (computers). Settings has a new part,
  Add-ons. After you press Get, your computer looks at saved pictures and gives
  them simple tags, such as hair color or scenery, so the Library's search
  finds them, and an open picture shows them. Pictures never leave the
  computer, nothing is said about sex, body shape or age, and Remove deletes
  the add-on and its tags.
- **Six more languages**: Filipino, Traditional Chinese, Italian, Indonesian,
  Vietnamese and Thai. That makes fifteen, all of them complete: the app, its tray and
  its notifications, and the messages of the Android app.
- **Stop watching from the browser extension**: a creator or tag you unwatch there
  is unwatched in the app, too. Downloaded files, history and favorites stay, and
  watched again within 30 days it is back with its settings and new posts. This
  and the next two need version 1.5 of the extension.
- A change that waited in the browser extension while the app was closed does not
  undo what you chose in the app since.
- **Your favorites on a site** can be added to the app's favorites from the browser
  extension. Favorites you have already are not changed.
- **7z and RAR archives are unpacked, too**, built in on computers and phones, also
  split into parts (`.part1.rar`, `.r00`, `.7z.001`, `.zip.001`, `.z01`), once all
  parts are there. A part that is missing is named.
  If you chose to delete archives after unpacking, 7z and RAR files go to the
  Recycle Bin; on Android, which has none, they stay.
- A locked archive says so in Downloads and asks for its password, which you can
  have remembered. Settings lists those you keep; they stay on your device and are
  not in backups.
- **Tools > Unpack archives** unpacks archives you have already, from the download
  folder, another folder or chosen files, and keeps them or puts them in the
  Recycle Bin.
- **Text size and high contrast** in Settings > Appearance. On computers, everything in
  the window can be shown up to twice as large.
- **A question before a very large download** (500 files or posts, 10 whole
  creators, or 5 GB where the size is known). From Batch and Favorites a whole creator
  counts as one. The setting was there before and did nothing; now it can be switched off.
- **Restore a backup on the first start.** Restoring shows what the file holds and
  asks before it takes over. On the first start it takes over at once, and names the
  download folder when the backup brought another one.
- The app looks for a newer version now and then while it runs, and says it once in a
  notification, unless those are limited to problems or off. About links to what is new.
- On a Linux desktop the proxy set in GNOME, Cinnamon, MATE or KDE is used. On Android
  the settings say that the system's proxy is not used.
- Help has topics on backup, History, Discord servers, updates, uninstalling,
  appearance, the keyboard and what differs on Android.
- Settings > Keyboard shortcuts lists the keys of the picture and video viewers.
- "Link list" can be the default download format, and the Logs page opens the log
  folder.
- The Windows setup speaks Indonesian and Thai, too. The Linux app brings letters for
  Thai, Arabic, Hebrew and Hindi.
- On macOS, shortcuts show Cmd, and texts speak of the menu bar.
- About lists the licenses of the parts inside the app.
- About and Help say that Kemono and Coomer have had no new posts for a long time
  and that their file servers often do not answer.

### Fixed

- Reset settings removed your proxy or Tor setting without a word. It stays now.
- After a reset or a restored backup, "Start when you sign in" and the language of the
  tray menu could differ from what the app really did.
- The schedule's time fields were the browser's own. They are the app's now.
- Pale grey text was hard to read on darker panels in some themes and looks.
- Some error messages, also in the Organize tool, showed in English in every language.
- With letters twice the size, words in the side menu were cut off.
- Linux: started for the tray on a desktop without one, the app stayed invisible.
  Without systemd, sleep, shut down and keeping awake are now said not to work.
- macOS: a click on the Dock icon brings a closed window back.
- macOS 11 is needed now: on older versions the app's colors could not be drawn.
- The descriptions of the packages named only Pawchive.
- A tall window could not be made to fit a small or much enlarged screen.
- The watchlist downloaded posts that your rules in Settings say to skip.
- A large watchlist took long to open.
- A long watchlist check could halve the speed at which downloads look up posts.
- A favorite tag from the browser extension's list became the whole creator, and
  plain lists of links gave imported favorites numbers instead of names.
- Links to a creator's other pages, or to the list of creators, were refused.
- A dropped or shared link of another site did nothing; the app says so now.
- Kemono and Coomer were not named where their links are accepted or their
  creators searched.
- "Download them again" forgot the missing files before it looked at the folder, so
  with a drive unplugged the record of them was lost. The folders are checked first.
- With its drive unplugged the Library said it was empty. It says now which folder
  cannot be reached, also when only comics, ZIPs or files it has no record of
  were in it, and forgetting missing files asks first.
- Blur did not cover the pictures on the PDF page.
- Thumbnails of deleted pictures stayed in the app's data. They are removed now.
- Forgetting downloaded files also forgets where videos and comics were left.
- Removing or clearing History also changes Statistics; the app says so, and asks
  before a single download is removed.
- Closing the viewer goes to the picture you reached, not to where you opened it.
- The Library asked the sites for creator pictures. It shows only saved ones now,
  kept when you download or look at a creator whose files you have.
- Your file filters (kinds, endings and names) did nothing for files from Mega, Google
  Drive and other hosts. They apply to them now.
- A file of yours could be overwritten by one from Google Drive, Dropbox or MediaFire
  of the same name and size. Only the very same file is replaced now.
- "Download again" kept the old file of a Dropbox or direct link although the link
  had a newer one. It is fetched again now; without "Overwrite" the old one stays
  beside it.
- The key in a shared link, such as a Dropbox one, showed in download names, History
  and the log. It is left out there now.
- A folder linked under many posts was downloaded once for each. It is fetched once
  now, a file you deleted is fetched again, and a backup carries that record along.
  Links you downloaded before this version are looked at once more, to note their
  files, and one you have moved away is downloaded again. A link its host says is
  gone, locked or closed is not asked about with every download.
- Links only a web browser can open (GoFile, MediaFire folders and others) were left
  out without a word. A download lists them now, and the post page no longer offers to
  download them.
- A shared folder with more than 2,000 files or deeply nested folders lost files and
  still said it was done. Up to 10,000 are listed now, and a folder that is still cut
  short says so.
- A private Google Drive folder ended as "Nothing to save", and a file over its
  download limit blamed the site. Both are failures that say why now.
- A link straight to a file on a server of its own was neither downloaded nor listed.
  One that turns out to be a web page is listed to open in your browser.
- One link downloaded from the Links tab was fetched again with the whole post, into
  another folder.
- **Large videos and archives on Pawchive were left out without a word.** The site
  has them for some weeks only, with a link instead of a place of their own. They are
  listed and downloaded now. (A video that breaks off starts
  over: the site does not let it go on in the middle.)
- A post the site could not deliver at that moment was passed over, and a new post of
  the watchlist was never offered again. The download now says that something is
  missing, and trying again fetches just that.
- A post whose details could not be read was saved from the listing, with a cut-off
  text and without some of its files, and counted as complete.
- When looking through a creator broke off, the files found by then stayed in the
  queue for ever. They are downloaded now.
- "Retry failed" no longer starts downloads you paused.
- A pairing code for the browser extension still worked after the connection was
  switched off and on again. Switching it withdraws the code now.
- What the browser extension added to the watchlist showed on an open Watchlist
  page only after leaving and returning. It shows at once now.
- A long queue of preview-only files waiting for temporary links could keep
  other files from downloading. Both kinds of download now make progress,
  even with only one transfer at a time. Thanks to
  @k2rr.
- A Google Drive file with a name in Japanese, Chinese, Korean, Russian or with
  accents was saved as "file-1", without an ending. It keeps its name now.
- Google Drive links shared before 2021 failed although they open in a browser.
  The key in such a link is used now.
- A Mega link to a folder inside a shared folder downloaded the whole share, and
  a link to a file inside such a folder was skipped as empty.
- One file that Mega would not give made a whole shared folder fail, or was left
  out without a word. The other files are saved now, and the download says why it
  is not complete. On other hosts, too, one file that fails no longer stops the ones
  after it.
- When Mega's free transfer limit was used up, a download gave up after an hour
  or two. It waits for the limit to reset now, without fetching the archives it
  has unpacked again. After changing your connection, pause and resume to try
  at once.
- One Kemono or Coomer media server that did not answer made every other file of
  the site fail for five minutes. Only the files on that server do now.
- On macOS, a SOCKS proxy set in System Settings was ignored and the app
  connected directly. It goes through it now, also when only the web (HTTP) proxy
  is set, and the connection check says when a setup script is all there is.
- Loading settings from a file could switch Tor or your proxy off without saying
  so. The proxy set in the app stays now.
- A list opened in a dialog, like the file sizes in the file filters, showed behind it
  and could not be clicked. Tips show over dialogs, too.
- "Downloaded" and "opened" marks are up to date on pages you return to, and when a
  download ends.
- Recent posts keeps its search and site when you go back and forward. A search or
  another site no longer resets the download folder, format and filters chosen there.
- On a Discord server, going back could show a channel in the list that was not the one
  on screen or downloaded.
- The slideshow of the Library no longer stops at a video that cannot be played.
- On Android, shared text that begins with a link and has more lines or words was
  ignored, or opened the wrong creator. All its links are found now.
- On Android, "Show in folder" and "Open folder" said the files were moved or deleted
  when the download folder was on a memory card. They open the folder now.
- On Android, opening a file on a memory card first copied all of it into the app. It
  opens at once now.
- On Android, files that failed because access to files was missing go back in the
  queue once access is allowed again.
- On Android 8 to 10, "Allow" did nothing after storage access was refused for good. It
  opens the app's settings now.
- On Android, the settings and the help now say that the app has to be open for
  downloads that wait for the download window or for disk space.
- A locked or damaged archive looked finished; only the log said it was not
  unpacked.
- Unpacking can be followed and stopped, leaves nothing behind when it fails, and
  looks at the free space first.
- Unpacked files get the date of the post, like other files.
- One full drive held up every download. Only those going to it wait now.
- With ZIP or comic as the format, a smaller picture now takes the place of one
  that cannot be had, as the thumbnail setting says.

## [2.6.0] - 2026-12-29

### Added

- **Comics and ZIPs in the Library**: the pictures and videos in the archives the
  app makes, and in any CBZ, show like those of other posts. They can be zoomed,
  played and put in a PDF, and nothing is unpacked. Archives a creator shared stay
  files of their post.
- **Search in texts and tags**: the search of the Library also finds words in the
  texts and comments saved with its posts and in their tags, and shows the line they
  are in. It works in every language and without a connection. Tags are found for
  posts downloaded from now on, and for older ones that are comics or were saved
  with their details (`post.json`).
- The Library can be sorted by the day posts were **posted**, and marks what came
  since you last looked as **new**.
- **Moving to another computer or phone.** "Organize downloaded files" can now
  also just remember the files where they are, without moving or changing any: the
  app then knows them, and posts that have all of their files count as
  downloaded. A run of moves remembers the files that were in their places
  already. On Android, where nothing is moved, the tool is on the Tools page as
  "Files you brought along". (ZIPs and comics are not recognized this way: a backup
  has them.)
- **A backup has the record of what you downloaded**: downloaded files and
  their copies, downloaded posts, which texts were saved and what you opened.
  Copy your download folder over, then restore: the app says how many of the
  files it found. A file is taken only when it is there, a record that is right
  is never replaced, and older versions can still read the backup.

### Changed

- Posts downloaded from now on have the title and day of the site in the Library,
  with every letter: a folder cannot have a ":" in its name. (While the download
  history is kept; "Forget downloaded files" clears them, too.)
- A very large Library opens many times faster, and takes much less memory: with
  200,000 files it was put together in seconds instead of almost a minute.
- A search in the Library lists the creators whose posts it found.

### Fixed

- On Android with an outdated system web view, the title and the open page's icon
  could not be seen in light themes.
- On a Linux without a font for them, names and texts in Japanese, Korean and
  Chinese were empty boxes. The Linux app has its own font for them now.
- On macOS, a download into a shared folder (SMB) that keeps accents or kana marks
  in another spelling goes on in the folder that is there, instead of failing with
  "File exists". Thanks to k2rr.

## [2.5.0] - 2026-12-26

### Added

- **Make a PDF** (Tools, or from a post or creator in the Library): turns saved
  pictures into a PDF to read, print or send. Pick a whole creator, some posts
  or single pictures, change their order, and choose one PDF per post or one
  for all, pages as large as the pictures or A4 and Letter, the original
  quality or a smaller file, and title pages. In original quality, ordinary
  JPEG pictures go in unchanged, long comic strips go over several pages on
  paper, and your files are only read.
- **Where is this from?** (Tools): drop a picture, video or any other file on
  the window, or choose one, and the app finds the posts it was in on
  Pawchive, Kemono or Coomer, even when it was renamed. Only the file's SHA-256
  is sent, never the file or its name. Tools is in the Android app now, too.
- **Follow one tag**: the watchlist takes a creator's tag, so only posts with
  it count as new. Press a tag, then "Watch this tag", or paste a link with
  `?tag=`. The browser extension can add one, too, from its version 1.4.0 on.
- **What changed in a post**: a post that was edited has an "Older versions"
  tab, which shows what an older version had beside today's: files that are
  gone or new, and the title and text line by line. One button saves what is
  gone.
- **Are my files still healthy?** on the Tools page reads every file saved from
  the sites and compares it with its checksum, also inside ZIP archives and
  comics. Files from Mega, Google Drive and other hosts have none, so they are
  not checked. Damaged files can be downloaded again: the damaged one
  stays beside the new one under another name. Files you edited are only named.
- **Comic book** (CBZ) as a format: the pictures of each post as one comic
  file with its title, artist, date, tags and text in it, for reader apps such
  as Komga, Kavita and Mihon. Pages you have already are taken from the disk,
  and files that are not pictures are saved beside it.
- **Link list**, beside Separate files, ZIP archive and Thumbnails: saves a
  text file with the address of each file for another download program, and
  downloads nothing. Files you have already and files with only a temporary
  link are left out. With "Save outside links" on, what the posts share on
  Mega, Google Drive and other hosts is in a second list, each link once, with
  the passwords they mention.
- **Discord servers** that Kemono keeps open like a creator: pick a channel,
  see its messages with files or links, download them, and follow a channel in
  the watchlist. The creator search listed them before, but could not open them.
- **Move to another site** (Tools): creators you follow or starred on Kemono
  move to Pawchive in one press, or the other way round, with their settings,
  notes and what you saw already. It says first who the other site has.
- **Download what a search finds**: search all posts of a site, press "Download
  the results" and choose how many, from the first 50 to the first 1,000. They
  can be by any creator, each goes into its creator's folder, and your filters
  pick from them.
- **Look for links in comments** (Settings > Downloads, off at first): links to
  Mega, Google Drive and other hosts, and archive passwords, count when they
  are in the comments of a post, too.
- **Google Docs, Sheets and Slides** that a post links to are saved as Word,
  Excel and PowerPoint files, with "Download outside links" on.
- **All of the words**: a filter can ask for posts with all of its words, not
  only with any of them.
- **Copy files that another post has** (Settings > Downloads, off at first): a
  file two posts share is in the folders of both. The second one is a copy on
  your disk, not another download.
- **Stop at posts already downloaded** (Settings > Downloads, off at first):
  downloading a creator again looks only through the new posts, once
  everything of the creator was downloaded without errors.
- **Posts by tag**: a creator link with `?tag=` shows and downloads only the
  posts with that tag. The tags on a post can be pressed, and open that
  creator's posts with the tag.
- **Older versions of edited posts** (Settings > Downloads, off at first):
  saves the files and texts an edited post had before in a folder "Older
  versions", with a list of what the site keeps in `versions.txt`. A file that
  is only a preview now is taken in full where an older version has it.
- **Files get the post's date** (Settings > Downloads, off at first), so they
  sort in the order they were posted.
- **Smallest and largest file** in the filters. Where the server says the size,
  a file that is not wanted is not downloaded; else it is not kept.
- The link of a video embedded in a post (YouTube, Vimeo and others) is listed
  with the post's links and saved with its text.
- The watchlist finds posts a site adds late, which stand further down the
  creator's list than the newest ones. When more than 25 turn up at once, they
  are shown but not downloaded unasked.

### Changed

- **GoFile** no longer lets programs read its folders, so the app does not try any
  more. Its links stay in the post's list and in `links.txt`, to be opened in the
  browser.
- Files behind a temporary link go first in the queue, before the link
  expires. The link the site sends with the post is used, which saves reading
  the post's page.
- When a file is only a preview now and its temporary link is gone, an older
  version of the post is asked for it by itself.
- A file the site does not have any more is not asked for again for a week,
  except when you try it again yourself.
- docs/COMPARISON.md checked again on 26 December 2026, this time against each
  project's source code as well as its pages. whyamihere773's app now sorts
  files you already have; Yuvi9587 has a second app made only for Pawchive;
  kumono is archived and left the tables. New rows show where other tools are
  ahead.
- The README and the website say more exactly what is checked: files from the
  sites have a SHA-256 to compare with, files from outside hosts do not. The
  privacy page says what "Where is this from?" sends.

### Fixed

- **Outside links** further down in a long post were missed when a creator was
  downloaded with neither the post text nor the links saved.
- The filters of a download were squeezed into each other.
- A search in a creator's posts said "50 of 50 loaded" while there were more.
- The filters "Only posts with" and "Skip posts with" find words in the tags of
  Pawchive posts, too: its lists write them in a form the app did not read.
- **Phones**: the buttons to paste a link and to queue many showed nothing at
  all on the pages of a creator, a post and a search. On narrow phones the
  watchlist had buttons off the screen. With large system text nothing leaves
  the screen any more.
- **Cancelled downloads from Mega, Pixeldrain and other hosts** left what they
  had so far on the disk, and so did failed files of a download taken off the
  list. ZIP downloads left an empty folder ".pawchive-staging".
- "Cancel" in the filters of a download kept the changes.
- All files of a post go into one folder. A post with a long title and a file
  with a long name got a second, shortened folder.
- A creator or favorite that could not be looked up was added with its number
  for a name, for good. Now nothing is added, and it says why.
- A Dropbox link that does not work any more fails at once as gone, instead of
  being tried again as if the host were busy.
- "Download again" in the history gets what that download had: the picked files,
  its filters and its folder, not all files of the posts.
- Without a connection the app says that it waits for the network. Lookups, the
  check of the watchlist and downloads under way waited without a word.
- The history says in plain words why files failed, and why a download cannot be
  started again.
- The watchlist no longer takes an old post for a new one when a newer post was
  taken down.
- Of two files with one name that a post has only for a while, one was saved
  twice and the other never.
- Search results and recent posts name the creators where the app knows them,
  instead of their numbers. Statistics and "Organize" know the creators of
  downloads with posts by several.
- "Queue many links" says which links it cannot use.
- "Nothing new" is only said when all files are there, not when some are gone
  from the site. Times like "40 seconds ago" go on, and the bar of a paused
  download stays where it was.
- **Android: saved files show in the gallery** and in other apps' file pickers
  at once. Before, only a file manager listed them.
- **Android: "Paste the link I copied"** pastes it. It only opened the keyboard.
- Android: with a system web view too old to run the app at all (before version
  92), it says so and closes, instead of leaving a black screen. The bars of
  the system keep the colors of the theme when Android makes the screen anew.
- Android: the title bar of a computer window no longer flashes at the start.
- Android opens links to Discord servers of Kemono with the app. "Download
  finished" has the app's icon, and its kind has a name in your language in
  Android's settings.
- The bar of something that takes its time moves. It stood still at a third
  before, as if that much were done.
- The small pictures under the viewer go along with the picture on show.
- Channels in the watchlist are named whole on phones, a running download shows
  its title over the whole width, and a tap on words that are cut off, as in the
  logs, shows them in full.
- A button pressed with the keyboard keeps the keyboard's place while it works.
- Nothing typed is lost any more: links that could not be added stay in the
  field, and so do those typed while others are looked up. A folder template is
  saved when a shortcut leaves the page.
- A link or file dropped on an open dialog, or a link pasted behind one, changes
  nothing. Dropped anywhere else, it never takes the place of the app.
- The countdown before the computer is shut down stays in sight, with its Cancel,
  wherever the page is.
- An export that cannot be written says so, and the table of the history opens
  in a spreadsheet with every letter right and no title taken for a formula.
- Browse shows at once when a creator or post was taken off the watchlist or the
  favorites on another page.
- The download list of the Power layout pauses and resumes a download that has
  failed files, too, and the list of failed files has the link of every post.
- A zoomed picture stays in view when the window changes its size, and a video
  that cannot be played only says so.
- Words in the bar at the bottom of a phone and in narrow choices are larger.
- "Load all" stops when you leave the creator. Space presses the button that has
  the focus in the picture viewers.
- Numbers are written as the chosen language does, "1 Posts" and the like are
  gone, and long words on the download button go on in a second line.
- After a failed check of a followed creator, an old post that moved up the page
  is not taken for a new one.
- Putting files in order follows a library that was copied to another folder.
- Cancelling a download never touches the unfinished file of another one that
  has the same link or took over its name.
- A file of an outside link that was replaced there while its download was
  paused is fetched anew, not put together from both, and a server that sends
  only a piece of a file is asked for the rest.
- Unpacking: a file whose Japanese name ends in 表 or ソ is no longer taken for a
  folder, the right password is found when the first file is empty, and names
  cannot hide the ending of a shortcut.
- An archive with a file that cannot be read any more can be repaired.
- The watchlist and the queue stay whole when the disk fails just as they are
  read, and posts a check of the watchlist found are queued at once, so none are
  lost when the app ends in the middle of it.
- Restoring a backup leaves a proxy or Tor that is set as it is. Without a word
  the next request could go out directly before.
- Android does not copy the app's history and settings to your Google account
  any more.
- A post cannot make the app ask an address in your home network, and an archive
  made to be slow to unpack no longer keeps the app busy.
- When more than 50 posts of a followed creator were new at once, only the first
  50 were found on Kemono and Coomer. Up to 500 are now.
- **The text, links, comments and outside links of a post** are saved when they
  were wanted only after its files, or failed then, and also when another post
  has all of its files. They come once, whatever your folders are called later,
  and not beside a ZIP that has them. (For posts downloaded before this version
  all of them count as saved.) With very long names they, older versions and ZIP
  archives went into another folder.
- The path and the name of a creator could not be read on a light picture. Words
  that are cut off show themselves in full under the pointer, and a post shows
  all of its tags.
- Downloads that only wait are not called running, and a log that cannot be read
  says so.
- **Outside links**: MediaFire links that begin with `http://` failed as gone.
  A word right after a link became part of it, an apostrophe cut it short, and a
  Google document linked twice was saved twice. One file of a shared folder that
  is refused no longer keeps the others from coming, and it says when a host
  gives a file only to a browser.
- **Phones**: with large system text, rows grow instead of lying on each other. A
  message with a button took most of the screen, "Allow" was under the button
  below at the first start, and with the keyboard up on a phone held sideways
  the field was hidden.
- Linux: on a desktop without a place for tray icons, closing the window ends the
  app instead of hiding it where nobody finds it.
- **A library damaged by the disk** is noticed also when only a part of it is.
  What can still be read is kept, instead of everything being started anew.
- "Download them again" for missing files, and for damaged ones, brings them back
  as they were: loose, in a ZIP or as a comic, and in the folder they were in,
  whatever the settings are by now.
- The download window and the free space to keep count from the moment the app
  starts. Some files were fetched before.
- Portable mode works for the AppImage and the Mac app: the `data` folder goes
  beside them.
- The Library names a creator by their folder when the files are not known.
- **A post in two downloads at once**, by itself and with its creator, was saved
  twice. Now one waits for the other, and skips what is there by then.
- **When one site asks to wait**, the downloads from the others go on. All of
  them stood still before, for up to five minutes.
- With "Unpack and delete the ZIP" the same ZIP was fetched again by every later
  download of its creator, and counted as missing.
- **When the app is closed in the middle**, a ZIP is still unpacked at the next
  start, and what was half unpacked, or half moved to another drive, is cleared
  away. With "Keep both", what was saved in the last seconds came twice.
- **Settings that cannot be read** when the app starts are tried again. If the
  disk still fails, nothing connects and nothing is written over them, so a proxy
  or Tor is not left out without a word.
- While a large creator downloads, the app writes much less to your disk: the
  whole list went there every two seconds.
- A creator or post that could not be looked up is tried again by itself, like
  files that failed. A list of posts that never ends is left.
- After the clock was set back, downloads waited for hours. In the nights the
  clocks change, "opens at" was an hour off.
- When the disk has no room for the list of downloads, the downloads wait and the
  app says so. Before, the list was lost when the app was closed.
- A page like "checking your browser" in place of a post's page counts as a
  failure that can be tried again, not as a file without a link.
- "Undo" of "Organize" brings every file back also when the disk refused a write
  in the middle of the run.
- **Large backups** can be restored. One of a long history (over 8 MB) was
  written, but not taken back. On a computer, an export that fails leaves the
  older file alone.
- A ZIP or comic whose server cannot be reached waits in the queue and lets
  others go on. It held its place for up to an hour, for each of its files.
- An outside host that does not answer is not taken for a missing network.
- "Organize" and its undo keep track of both files when two posts share one, so
  the health check does not leave one out. An archive with a page that cannot
  be read counts as damaged.
- The watchlist no longer misses a post that came while the site could not be
  reached.
- "Shut down when done" waits for a check of the saved files, too.
- A post saved as a web page (`content.html`) cannot run anything when opened,
  nor sign in to somebody's network folder on Windows.
- Keys do nothing on the page behind a dialog or the viewer, and Enter that ends
  a word of a Japanese, Korean or Chinese keyboard adds nothing yet.
- "Clear history" could not be read in the light themes. In German, French,
  Spanish and Japanese the main download button did not fit beside the posts.
- Help and About say what is so: that the app connects to Kemono, Coomer and the
  file hosts, too, which files are checked, and what is different on a phone. A
  backup can have 1 GB, not 128 MB.
- The translations use one word for one thing, and name pages and buttons as
  they are called. In Russian "About" was called "About the extension".

## [2.4.0] - 2026-12-24

### Added

- **Layouts**: Settings > Layout arranges the window in one of four ways.
  Simple is one small window (paste, pick, done); Standard has the menu, the
  posts and their details side by side; Power shows posts in a table that
  sorts, with the download list always in view; Gallery puts the pictures
  first. Each part can also be switched by itself. Only the arrangement
  changes: every feature is in all of them. New installs start in Simple,
  existing ones stay in Standard.
- **Connection help** in Settings > Network, and wherever a site cannot be
  reached: it tries each site, says in plain words what is wrong, and finds
  Tor or a VPN program running on the computer that can be used with one
  press.
- **Why files failed**: a download with failed files says the reasons in
  plain words and what helps with each.
- Posts as pictures, a list or a table, with the details of the post you
  picked beside them, and arrow keys that move through all three.
- A calendar of its own for the date filters, in your language and with the
  keyboard, instead of `mm/dd/yyyy` fields.
- More keys: Ctrl+A picks every post shown, Shift with the arrow keys picks
  posts on the way, Down starts at the first post, and Ctrl+F goes to the
  search field of the page you are on.
- The download list of the Power layout shows the speed and the time left of
  each download, stops a single one and folds away.
- A watchlist of more than 8 creators can be searched, or kept to those with
  new posts.
- If the app cannot start, it says why and offers to try again.
- Five more themes: Ocean, Cherry, Pitch black, Paper and Mint.
- A website at https://voxdroid.github.io/PawchiveDownloader/ in all nine
  languages: the live demo, a short narrated film, a full comparison page, a
  build-and-develop guide, site search and a switcher for every look. Its
  source is in `site/`.
- **Folders** in Settings > Downloads: a folder for each post, or everything
  of a creator in one, without looking for the templates (#66).
- **Pictures and videos on the whole screen**: on a phone the viewer is like
  the phone's own gallery, without the bars of the system. A tap hides the
  buttons, a picture follows your finger to the next one, and down puts it
  away. On a computer, full screen shows only the picture until the mouse
  moves.

### Changed

- **A new design**: square edges, strong colors, larger buttons and text that
  is easier to read, without boxes inside boxes. Every page was made again,
  with nothing taken away: options most people never need wait behind **More
  options** and **Filters**, and pages opened rarely under **More** in the
  menu.
- **New icons**, drawn for the app in two tones, larger and easier to tell
  apart. The logo takes the colors of the theme and the look.
- All eleven themes and six hand-drawn looks were done again for the new
  design. Your theme, accent and look stay as they are.
- The app draws its own title bar, scrollbars, dropdowns, color picker and
  tooltips (with the keys shown as keys), and pages, buttons and lists move
  more smoothly. Animations still follow the setting and the system's reduced
  motion.
- What belongs to a web browser is gone: F5 no longer reloads the window,
  Ctrl+P no longer prints it, and a link held with Ctrl or Shift opens in the
  app instead of a window of its own.
- **Fast mode** says what it does: posts open with every file picked.
- The request to support the project is a line after a larger download and on
  the About page instead of a card in Downloads.
- docs/COMPARISON.md checked again on 11 December 2026 against each
  project's own pages. Several tools changed since November: whyamihere773's
  app now has an offline gallery and retries failed files by itself, and
  turned Kemono and Coomer off for now; Yuvi9587's app downloads from outside
  hosts; gallery-dl moved to Codeberg. Cells the projects' current
  documentation no longer backs are now "-", and star counts are gone.
- Updated components: Svelte 5.60.2, Vite 8.4.1, serde_json 1.0.156 and
  others.

### Security

- **Pictures and videos go through your proxy**: previews of the sites were
  loaded by the window itself, around the proxy or Tor set in the app. The
  app now fetches them like everything else, and the window is not allowed to
  reach any site.
- **System proxy**: "Use system settings" now uses the proxy set in Windows
  and macOS; it was ignored before. A setup script (PAC) cannot be read, and
  Connection help says so.
- **No silent direct connections**: a proxy address the app cannot use is
  refused when you enter it, instead of leading to a direct connection.
- **The browser bridge checks every address it is sent**: links found in a
  post's text, file addresses and thumbnail addresses are all checked before
  anything is fetched. Before, only links sent without any post text were
  checked, so a paired caller could point the app at a computer on your own
  network. (#57, #58)
- **More local addresses are refused**: the check now also refuses
  0.0.0.0/8, carrier-grade NAT, multicast, reserved, benchmarking and
  documentation ranges; IPv6 addresses that carry an IPv4 one (compatible,
  NAT64, 6to4, Teredo), site-local and multicast IPv6; and local names (a
  single word, `localhost.` with a trailing dot, `.local`, `.internal`,
  `.lan`, `.home.arpa`). 23 such forms got through before. A name that only
  turns out to be local when it is looked up is not caught yet. (#58)
- **No redirects from the internet to your network**: a download no longer
  follows a redirect from a public server to a local address. Redirects
  within a local network still work, and the limit of 8 redirects is the
  same. (#58)
- **Direct links are web links only**: a direct download must be `http` or
  `https` and is never fetched from this computer or a private or link-local
  address. (#57)
- **Download folders are checked wherever they come from**: a folder set for
  a single download, or kept with a watched creator in an imported backup,
  has to be a usable folder just like the one in Settings, and a folder path
  longer than 1024 characters is not accepted. (#57)
- The bridge checks the site and creator id of a creator it is asked to
  watch. (#57)

### Fixed

- **The Library on Android** no longer runs out of memory with large pictures.
  Android's own decoder makes the small copies while it reads a picture, the
  viewer gets a copy as large as the screen needs, videos show a still
  instead of a player each, and the pictures you are looking at come first.
  With pictures of 25 to 60 megapixels the app needs about half the memory at
  its peak.
- **A ZIP archive never loses files.** Downloading a post again as a ZIP with
  "Replace it" and "Skip files I have" could write a new archive without the
  files the old one had. An archive that is there now gets what it lacks and
  keeps the rest, a lost part of a split archive is made again, and one that
  cannot be read is kept under another name.
- **A ZIP archive that lacks files is not done.** It used to count as
  downloaded, with no way to get the rest. Now it says which files are missing
  and why, and Retry adds only those.
- **A short loss of the connection** made every file fail for five minutes as
  if the site's servers were down. The app now asks the site first and waits
  for the connection; Retry always tries the servers again.
- **Hundreds of downloads at once** no longer slow the app down or freeze it.
- The History opens again when a damaged backup gave it an impossible date.
- A folder or file name template that is too long is refused while you type,
  instead of being replaced by the default; and a setting that cannot be saved
  stays as it was.
- A proxy address you were still typing is no longer saved unchecked when you
  choose another kind of proxy.
- The Library showed files kept in one folder per creator under a creator
  that does not exist when it had no record of them. They now stand with
  their posts.
- A post's date is the same in the app and in the name of its folder,
  wherever you are.
- Small copies of photos in the Library stand upright when the camera was held
  sideways. Copies made before stay as they are.
- Bars that are wider than the window, such as the parts of Settings, move
  with the mouse wheel and have arrows at their ends.
- Removing a creator from the watchlist, several favorites, or one with a note
  asks first. Favorites that a filter hides are not removed with the others.
- Posts picked before a search of a creator's posts stay picked, and a
  download of what a search found says so.
- Links pasted into the batch window are still there when it was closed
  without queueing them, and links of other sites are counted.
- The Library is as you left it when you come back to it.
- In very small windows the menu, the first start, dialogs, the viewer and the
  start page fit, and high contrast shows the focus and every switch.
- The progress of a download no longer counts canceled files as saved.
- Statistics names the months in the app's language, and durations in
  Japanese are in Japanese.
- Settings > Network says that nothing connects while a custom proxy is
  chosen without an address.
- **Files of different posts are all kept, whatever the folders.** With a
  folder for each creator, a file with the same name as one of another post was
  left out, or written over it with "Replace it"; so could comments,
  announcements, archives, files from outside links, and a download tried
  again. The app now remembers which post each file name belongs to, and the
  second gets the ID of its post in the name. Two files with one name in the
  same post are numbered.
- **A file deleted by hand is downloaded again** also when a file of another
  post has its name by now.
- **A download that is running says so.** When every file had started while
  the posts were still being looked up, as with a single post, the list showed
  "Queued" with no speed and no file name until the job was done.
- **Back on Android** goes from a post to its creator and on to the start, as
  the arrow in the app does, and from the start it always leaves the app
  running, so downloads go on. It used to leave the app from any post, and
  could close it.
- **Trying a cancelled download again** goes on looking through the creator where
  it was stopped. It used to fetch only the posts found until then and say it
  was done. It also no longer leaves out the file that was just being saved
  when tried again at once, and lets no two files write to the same name.
- A lookup that ended just after its job was cancelled no longer brings the job
  back as failed, and removing a job right after cancelling it leaves no partial
  file behind.
- **Retry failed** no longer starts what was cancelled on purpose. A file tried
  again, also by itself, goes on with a lookup that had failed instead of
  leaving its job queued for good.
- The buttons of the picture viewers are light on their dark ground in the light
  themes too.
- Going back right after opening a link no longer brings the link's page up
  after all.
- **Undo in the organizer**: when another program held the undo log just as
  a run ended, the log was deleted and the run could not be undone.
- **The organizer stands being cut off**: an undo interrupted while two files
  traded names could leave one under a temporary name; a run that stopped
  before its first move hid the undo of the run before it; and a move made
  just before the app was closed was missing from the undo. A file moved to
  another drive is now safely on it before the original goes.
- One file with a name that cannot be written down no longer stops the whole
  run of the organizer.
- **Files from outside links** (Mega, Google Drive and others) replaced a
  file of the same name but another size. They now follow the setting for
  files that already exist: keep both, replace or skip.
- **Undoing the organizer with a USB drive unplugged** threw the undo away.
  It is kept now, until the drive is back.
- **Unpacking an archive again** replaced files you had changed in its folder,
  and two files whose names are the same on your system replaced each other.
  The new one is numbered instead.
- Two outside links saved to one folder at the same time could write into the
  same file.
- A damaged file in an unpacked archive is no longer left looking whole.
- Moving on in the picture viewers before a picture had arrived could show the
  next one as failed, or hide a video, once the first one came.
- A download added during the countdown to sleep or shut down could freeze
  the queue until the app was restarted.
- Choosing another action during that countdown, such as Sleep instead of
  Shut down, still did the first one. Cancel now works up to the last moment,
  and the computer no longer sleeps or shuts down, nor the app quits, while
  files are being organized.
- Searching a creator's posts right after opening the page could leave out
  the accounts linked to that creator.
- "Load all" is off while a page of posts is loading, when it did nothing.
- The full-screen button no longer shows full screen as on when the system
  refused it.
- A change that could not be saved now says why instead of doing nothing: the
  watchlist's auto-download, mark as seen and remove; resetting the settings
  and forgetting files; the browser extension's switch and removing a paired
  browser; turning on the history; and the log level.
- Favorites that could not be read have a Retry, and Logs says when its lines
  could not be copied.
- A run of the organizer that could not write its undo log counted a file
  twice in its report when two files traded names.
- A disk that filled up while a thumbnail was saved could leave a cut-off
  one in the Library.
- Shift+click picked everything from the top of the list when the post or
  file clicked before was filtered out by then.
- Space on a button inside a post or a file also picked it.
- Recent posts say so when more of them cannot be loaded.
- While downloads wait for room on a full drive, the log says so once instead
  of every few seconds.
- A creator's page says that it is loading instead of "No posts match these
  filters" until the first posts are there.
- On phones and tablets, switches are easier to hit with a finger.
- A video that has a preview but cannot be played says so instead of loading
  forever.
- In the Library's viewer, Tab stays inside it, and closing it goes back to
  the file it was opened from.
- **Big pictures in the Library**: pictures and short videos are shown whole
  up to 1 GB; a bigger file is refused, since no window could show it and it
  may not be what its name says. Big files are read two at a time, and when
  the computer runs out of memory the picture fails to load instead of the
  app closing. Videos over 16 MB are still played in 4 MB parts. (#57, #58)
- **Thumbnails**: a picture built to take up huge amounts of memory once
  opened (a decompression bomb) no longer gets a thumbnail, while very long
  comic strips still do; the limit is the memory a picture needs, not its
  size in pixels. (#57, #58)
- The Library's player no longer gets an error when it asks for a part of a
  video in a form the app can't read; the whole file is sent instead, and a
  part past the end is still refused. The bytes sent always match what the
  app says it is sending. (#58)
- On Android, videos scrolled out of sight in the Library let go of their
  thumbnails, so long scrolls no longer run the phone's web view out of
  memory. (#57)
- The same post downloaded twice with different links is no longer taken for
  a duplicate and skipped. (#57)
- A watchlist check that was cancelled or only covered some creators no
  longer counts as the last full check, so the next one isn't skipped.
  (#57)
- A folder name cut short to fit no longer ends in a dot, which Windows
  can't use; folders nested very deep are shortened so the whole path stays
  under 240 characters; and backslashes and a trailing slash in the ZIP
  archive name pattern are read as folders, the same way in the app and in
  the downloader. (#57, #58)
- The comments and links files saved next to a ZIP archive, and a creator's
  announcements file, get safe file names like everything else. (#57)
- A post title or link with quotes no longer breaks the post page saved with
  a download. (#57)
- A Mega folder link whose key has special characters opens. (#57)
- Links in post text lose trailing `:`, `!`, `?` and `>` as well as the
  punctuation trimmed before, so a link at the end of a sentence works.
  (#57)
- A post's Download button shows for every link the downloader can fetch,
  including `db.tt`, Google Drive download links and direct links to files,
  and never for links that aren't `http` or `https`. (#57)
- Linked accounts loaded for one creator can no longer show up on the next
  creator's page when you switch quickly. (#57)
- Organize downloaded files reads Windows paths written with backslashes.
  (#57)
- The update check still finds the newest version when GitHub's list of the
  last 30 releases has no stable one. (#57)
- Keyboard focus moves into the picture viewer when it opens, Tab stays
  inside an open dialog or the viewer, and focus goes back to the button
  that opened it on close. The creator picture button in a post has a name
  for screen readers. (#57)

## [2.3.0] - 2026-12-06

A Tools page sorts the files you already have into the folders and names set
in Settings, also files from KemonoDownloader and other downloaders, and six
hand-drawn looks redraw the whole app.

### Added

- A Tools page in the desktop app, with Organize downloaded files: it
  renames and moves files you already have to the folder and file names set
  in Settings, also files saved by older versions or by other downloaders
  such as KemonoDownloader. Files are recognised by their content, so their
  old names do not matter. The creators come from the app's records and
  from folder names, and more can be added by their link. Every move is
  shown before anything happens; files are never overwritten (a name
  already taken gets a number), extra copies and unknown files stay where
  they are, a post's own notes and texts go along with it when they sit in
  a folder of that post's own, and folders left empty are removed. A run
  can be undone, also in part when some files changed since, and files the
  app did not know before are known after it. Names holding the download
  day keep each file's own day. A run cut short (the app closed, a drive
  pulled) can still be undone, and leaves no half-copied files behind. New
  downloads wait while files are being moved, and the queue says why. A
  long list of files that could not be moved shows the first fifty; the
  logs hold all of them. (#44)
- The Missing files check is also reachable from the Tools page.
- Hand-drawn looks, an extra choice in Settings > Appearance > Look: Night
  ink, Sketchbook, Riso print, Blueprint, Neon and Sticker pack. Each one
  redraws every icon in its own style (wobbly ink, pencil with hatching,
  two offset print inks, drafting lines, glowing tubes, die-cut stickers),
  brings its own colors, paper or wall, panels, buttons and highlights,
  and puts a waving cat on empty pages. The icons are drawn by the app
  from the ones it already has, so the looks add little to the download.
  Standard stays the default and keeps the theme and accent color chosen.
  With Windows high contrast on, the app uses Standard until it is off.

### Changed

- Ctrl+8 opens Tools in the desktop app, so Logs moved to Ctrl+9; Settings
  stays on Ctrl+,. The sidebar's tips no longer name Ctrl+10 and up, which
  never did anything.
- Updated components: Tauri 2.13.0.

### Fixed

- One broken post in the site's answer (a missing id, a title or file of the
  wrong kind) no longer loses the whole page of fifty posts, a creator's
  scan, its comments, announcements or linked accounts, or the creator
  search list; only that entry is left out. A page with left-out posts no
  longer looks like the last page, so the rest of a creator still loads.
- A post the site lists twice, or the same post number under two creators,
  is downloaded once each instead of twice or not at all, and tags, linked
  accounts and new posts are shown once.
- Pages someone waits on (a creator, a post, a search) give up within
  seconds when the site is rate limiting or unreachable, instead of waiting
  up to many minutes. Every request now has a time limit, and an answer
  larger than 256 MB is refused.
- When the creator list cannot be refreshed, the old list is used without
  trying again on every search.
- Text with thousands of nested tags, and comments listed many times or
  replying to each other in a loop, no longer freeze a download; every
  comment is still saved once.
- A post id from the site can no longer point outside the download folder.
- The same download asked for twice at once (two clicks, the browser
  extension and the app together) is queued once.
- A file being retried keeps its name to itself, so another download cannot
  write into it meanwhile, and a file left at its name by something else is
  checked before it counts as done.
- A file from Google Drive or another outside host whose real name is
  already taken in the folder is numbered instead of replacing the other
  file.
- A watched creator's new posts are queued once, also when a check and a
  click on Download new happen together.
- Settings, favorites and the saved queue are no longer overwritten with an
  older copy when two changes happen at the same moment: a note edited while
  its favorite downloads is kept, and a removed favorite stays removed.
- Saved downloads or watched creators the app cannot read (for example from
  a newer version) are kept instead of deleted.
- File names with some unusual letters (such as the Kelvin sign) no longer
  close the app, and Windows device names written with superscript digits
  (`COM¹`) are renamed like the others.
- Notifications and job titles say "Posts: 1" instead of "1 posts", in
  every language.
- Pages that could not load (Downloads, History, Watchlist, Stats) say so,
  with Retry, instead of loading forever.
- The browser extension's connection in Settings says it could not start
  (its ports taken) instead of "Starting" forever.
- Errors that went unseen now show: exporting or editing favorites,
  exporting failed files, clearing finished downloads, queueing a watched
  creator's new posts, and links of a batch that could not be queued.
  Clearing the history no longer shows an error and a success together.
- A watchlist check that could not reach some creators says so instead of
  "nothing new"; adding, importing and Download new ignore repeated clicks.
- Importing settings applies what the app accepted, so a file with an
  unknown language or missing values no longer breaks the page.
- In Recent posts, two posts from different sites with the same number are
  both shown and selected separately, and a doubled entry from the site no
  longer stops a list from drawing.
- On narrow phones the creator page, a post's long filter labels (German,
  for example), the watchlist and the stats fit the screen.
- Finishing the first setup on Android no longer raises an error in the
  background.

## [2.2.0] - 2026-12-04

The app now runs on Android phones and tablets, from the same code as the
desktop app, and a fresh install starts with a short setup.

### Added

- **Android** (8.0 and newer): the whole app, with the same download engine.
  - Phones get a bar at the bottom with Browse, Downloads, Library and
    Watchlist, and More for the other pages; tablets keep the sidebar.
    Every page fits a phone's width, and the download bar stays at the
    bottom, just above that bar. A creator's filters fold behind one
    Filters button, with the number in use, so the posts start higher, and
    the Ko-fi card in Downloads sits under the downloads.
  - Held sideways, a phone gets the download options behind one button and
    a lower creator banner, so the posts keep most of the screen.
  - Downloads keep going in the background, with their progress in a
    notification and a notification when they finish. Back on the first page
    leaves the app running; swiped away from the recent apps, it stops, and
    the queue resumes when it is opened again.
  - Share a link to the app from any app, even inside a longer text, or open
    Pawchive, Kemono and Coomer links with it.
  - Downloads go to `Download/Pawchive`, where gallery and file apps see
    them. Downloaded files and folders open in other apps (Show in folder
    opens the system's Files app at the file's folder, also on phones whose
    own file manager is another one), and settings, backups, history and
    favorites export and import through Android's file dialogs.
  - The status and navigation bars follow the theme, also after the
    system's text or display size changed while the app was open.
  - Large system text sizes are followed, also when changed while the app is
    open: the labels of the bottom bar and of filter buttons shrink to fit
    (or take a second line) instead of being cut off, and the search, filters
    and buttons of History, Downloads, Favorites and Statistics take lines of
    their own. With very large text, Browse takes its layout for narrow
    phones.
  - On phones a post's title takes the whole width under the creator, the
    date and the buttons; the trail of pages in Browse keeps the last two,
    with … for the ones before; the arrows of the image viewers sit under
    the picture, which gets the whole width; and the download totals show
    two by two.
  - Back closes an open dialog or image viewer, as it does the More sheet,
    instead of leaving the page under it.
  - The bottom bar steps aside while the keyboard is up, so the page keeps
    more of the screen.
  - The image viewers take a pinch to zoom, a double tap for the actual size
    and a swipe for the next or previous file, and leave out the list of
    keyboard keys.
  - It behaves as an app, not a web page: two fingers zoom only the pictures
    in the viewers, never the whole app; a tap no longer flashes a box; and a
    tapped button no longer stays lit, but shows its hover look while it is
    pressed.
  - On Android 12 and later the splash screen fades straight into the app,
    without an empty screen and a loading page in between.
  - Text that speaks of the tray, the window or the keyboard has an Android
    wording in all nine languages.
  - When Android System WebView (or Chrome, which takes its place on some
    phones) is too old for the app's pages, older than version 111, the app
    says so at start, with a button to update it from the Play Store.
  - Official builds include a signed APK for 64-bit and 32-bit ARM phones
    and tablets, on Ko-fi next to the desktop installers.
  - Not on Android: the tray, start at sign-in, the browser extension,
    watching copied links, sleep or shut down when done, a folder chosen per
    download, full screen and keyboard shortcuts.
- **A first-run setup**: a fresh install asks for the language, then for the
  download folder, or on Android for what the system has to allow (access to
  files, notifications, opening site links), each with its state and a button
  to allow it. Updates from earlier versions never see it.

### Fixed

- Rows no longer show through above the bar of Settings sections when it is
  pinned at the top.
- Rows scrolling under the address bar of Browse no longer show in its
  rounded corners.
- Counts no longer read "1 posts", "1 pages" or "1 watched creators" in the
  remembered files, missing files, creator scan and restored backup messages.
- Addresses such as `javascript:`, `file://` or `ftp://` in Browse are
  refused instead of being searched as a creator's name or read as a site
  page.
- Without a connection, the Browse pages say within seconds that the server
  could not be reached, instead of showing Loading for up to an hour.
  Downloads still wait for the connection to come back.
- A post, creator or search that answered late no longer replaces the page
  opened after it.
- The search field of Recent posts no longer runs off narrow screens, and
  the address bar shows the site and the search the list shows.
- Long lists of posts no longer stutter in a fast scroll, most of all on
  phones.
- A download cut off by closing the app continues into its unfinished file
  when the queue resumes, instead of starting again under a new name such as
  `name (1).jpg` and leaving the unfinished file behind.
- **A proxy that cannot be used no longer lets the app connect directly**:
  when the proxy address in Settings was not valid, the app went on without
  it and connected straight to the sites. It now connects to nothing and says
  why until the proxy is fixed or turned off.
- The welcome screen fits small windows: the languages are three to a row
  and the page sits in the middle, so the button is never pushed out of view.

- Settings and favorites files bigger than 8 MB are refused with a message,
  as backups already were, instead of being read whole into memory.
- The browser extension can only add a real creator to the watchlist: empty
  or overlong names and ids are refused, and the bridge accepts only a
  numeric port after `127.0.0.1` or `localhost`.

- **A damaged library no longer stops the app from opening**: when its
  database file could not be read, the app closed at once without a word. It
  is now kept aside, renamed with the time, a new library is started, and the
  app says so with a button to show the old file.
- Settings whose control would squeeze their text (on a tablet, or in a
  narrow window) put the control under the text.
- Opening a file that is not text (in the batch queue or favorites import)
  says so in words instead of showing a system message.
- A download folder picked in Settings or the setup screen is checked at
  once, so a folder that cannot be written to (such as Program Files) is
  refused with a message instead of failing at the first download. A backup
  or settings file whose download folder cannot be used on this device keeps
  the folder in use.
- The free-space and schedule banner above Browse is no longer partly hidden
  under the address bar.
- The image viewers stay within the window when a file's name is longer
  than the window is wide (common on Coomer), instead of the picture running
  off its edge.
- Actual size in the image viewers (the 1:1 button, the 1 key and a double
  click) shows one image pixel per screen pixel on high-resolution displays
  too, as its tip says, instead of zooming in further.

## [2.1.2] - 2026-12-01

Mega folders download real, working files under their real names and every
Mega file is checked (issue #27), "sleep or shut down when done" waits for
downloads queued in the meantime, and archives from Japanese Windows unpack
with their real names.

### Changed

- **The update check only announces published releases**, so it never
  points to a version that cannot be had yet.
- Updated components: Tauri 2.12.7, Svelte 5.59.2, Vite 8.4.0 and others.

### Fixed

- **Mega folders download real, working files**
  ([#27](https://github.com/VoxDroid/PawchiveDownloader/issues/27)): a Mega
  folder shared inside other shared folders gives each file one key per
  share, and the app took the first instead of the one the link opens. Its
  files were saved under their Mega handle (`CxclUJwQ`), without an
  extension and still encrypted. The key is now the one the file's name
  decrypts with, so it can never be taken by mistake.
- **Every Mega file is checked**: the decrypted file is compared with the
  check Mega keeps in its key (its MAC), so a damaged download is fetched
  again instead of being kept, and a link whose key does not open its files
  stops with that reason instead of saving noise.
- **A Mega file cut short while decrypting is not damaged**: files were
  decrypted in place, so a decryption interrupted by closing the app was
  done a second time over the half that was already decrypted. They are now
  decrypted into a new file, and the download stays as it was until that
  file is complete and checked.
- **Mega links with the key written after them work**: posts often give the
  key apart (`mega.nz/file/ID #KEY`, or "Key: KEY" next to the link). It is
  now joined to the link, also for posts the browser extension sends.
- **Several links of one host in a post get a folder each** (`Links/Mega/1`,
  `Links/Mega/2`): two shares with a file of the same name wrote into one
  file, at the same time when they downloaded side by side.
- **Two files of one shared folder with the same name are both kept**: the
  second is numbered instead of replacing the first.
- **Dropbox folders are named after the folder** (`Process Videos.zip`)
  instead of the id their link ends in.
- **Mega's transfer limit says so**: when Mega's free transfer quota is used
  up the download says it goes on when the quota resets, instead of
  "HTTP 509".
- The log names each outside link's files and host, so a report shows what
  was downloaded from where.
- **Sleep or shut down after the downloads waits for new ones**: downloads
  queued during the minute before the computer slept or shut down (by hand,
  by the watchlist or from the browser) were cut off by it. The countdown now
  waits for them and starts again when they are done, with the action still
  chosen.
- **Japanese file names in archives**: ZIP archives made on Japanese Windows
  store names in Shift-JIS without saying so, and they were unpacked under
  garbled names (`âCâëâXâg`). They now keep their real names.
- **Archives with names Windows cannot hold unpack**: a name such as `a:b`
  or `CON` made the whole archive fail; such names are now cleaned like any
  other file name.
- **The size limit of unpacking counts real bytes**: it trusted the sizes an
  archive declares, which a crafted archive can understate to fill the disk.
- **MediaFire files keep their names**: they were saved with `+` for every
  space (`C.+Valley+1.1.zip`); the name MediaFire gives with the file is now
  used, as for Dropbox folders.

## [2.1.1] - 2026-11-25

Security and reliability fixes from a full audit: the browser bridge can no
longer be paired by guessing or write outside your download folder, a failed
first watchlist check no longer floods you with "new" posts, and the Library
viewer, imports, favorites and watchlist cards behave as they should.

### Security

- **Pairing codes cannot be guessed**: five wrong codes withdraw the code on
  show. Before, another extension or a program on the computer could try all
  million six-digit codes in the two minutes a code lasts.
- **The browser bridge cannot choose the download folder**: a folder sent
  with a download from the browser is ignored, and files go to the folder in
  Settings. A paired caller could otherwise write files into any folder,
  such as Startup.
- **Only web and mail links open**: links in posts are opened only when they
  are `http`, `https` or `mailto`, never a file or another program's scheme.

### Fixed

- **A failed first watchlist check no longer floods you with "new" posts**:
  when the first check of a creator failed (offline, the site down), the next
  good one reported their whole first page as new, and with automatic
  download on, downloaded it all. It now takes the starting point instead.
- **A re-download that fails does not keep the old file**: after a failed
  try that removed its partial file, a file being downloaded again (or
  replaced by the Overwrite setting) could be marked done with the old copy
  still in place.
- **Downloading again keeps a paused download paused** and a creator scan
  scanning, instead of queueing it.
- **The Library viewer stays on its picture** when the list changes while it
  is open (a download finishing puts new posts first), and the Library reads
  again when a download finishes during a scan instead of missing it.
- **Long videos in the Library are read a piece at a time** whatever range
  the player asks for, instead of loading a whole multi-gigabyte file into
  memory.
- **Files saved by Windows Notepad import**: a byte order mark at the start of
  a settings, backup or favorites file no longer breaks the import or drops
  the first favorite.
- **Importing a file that is not settings says so** instead of reporting
  "Settings imported" while nothing changed; a setting that cannot be saved
  no longer stays on screen as if it were.
- **Favorites are added once**: a link pasted twice, or one already in your
  favorites, is no longer counted as added (and no longer looked up on the
  site); "Those are in your favorites already" says so.
- **Importing a watchlist skips creators you already follow** instead of
  looking each of them up on the site again, and the Watchlist page reads its
  list once when it opens.
- **A post with nothing to save says so**: no file picked and "Save post
  text" unticked no longer queues an empty download.
- **Browse follows your default options**: a page opened before you changed
  the download mode, text, skip or filter defaults in Settings now uses the
  new ones.
- **The same message shows once**: pasting the same wrong link twice no
  longer stacks copies of the same notice.
- **The download schedule closes on daylight saving night**: an opening time
  in the hour the clocks skip no longer leaves downloads running all night.
- **On Linux, folders that differ only in case are both in the Library**.
- **"Last seen" for paired browsers is written at most every 30 seconds**,
  not on every call, and a browser removed in Settings cannot come back
  through a call that was running at the same time.
- **Watchlist cards stay inside their border**: a creator with new posts no
  longer pushes the "new" badge and the download button past the edge of the
  card, and post dates show in full next to titles that are shortened.
- **Creator pictures that cannot load show initials**: in Browse, creator
  search, the watchlist, favorites and the Library, a picture that is
  missing or cannot load (offline, removed, a site that is down) shows the
  creator's initials on a color made from their name instead of a
  broken-image symbol. The initials also show while the picture loads.
- **Blur previews covers the Library**: with the setting on, Library tiles,
  video tiles and the Library viewer stay blurred until pointed at, as
  thumbnails in Browse already did, and so does video in the Browse viewer.
- **Search fields show focus around the whole field**: the settings, help
  and other search boxes with a clear button drew the focus ring around the
  text only, cutting the button off; the filter terms field had a second
  ring inside its own.

## [2.1.0] - 2026-11-24

The Library: an offline gallery of everything in your download folders,
with zoom, full screen and video playback. Also previews that load again,
Back and forward in Browse, files deleted from disk downloaded again, a
redesigned pairing with the browser extension and evenly centered icons.

### Added

- **The Library shows everything in your download folders**: not only the
  files the app recorded, but also images and videos it has no record of,
  saved by another install (the portable and the installed app, another
  computer), by the browser extension, or before the history was cleared.
  They are placed by the folder names the app writes
  (`Site/Creator (service)/date Title [post id]/`, also with files of
  unpacked archives and outside links below a post), joined to the post and
  creator the app knows, and grouped by folder when the layout is different.
  The download folder and the folders of past downloads are scanned when the
  Library opens (no network, a second or so for thousands of files). The
  window still never names a path: found files get an id from their path,
  size and time, and only files found by the scan are served.
- **Library: an offline gallery of your downloads**: a new page shows the
  images and videos the app downloaded, by creator and post, straight from
  your disk with no site and no network. Search creators and posts, show
  only images or videos, sort, and pick the tile size; video tiles play muted
  when you point at them. Thumbnails are made once (480 px, cached in the
  app's data folder). Files deleted or moved since are left out and counted.
  The window reads the files through a private `pdl-media` protocol that only
  serves files the library recorded, by content hash and never by path, and
  only images and videos, with byte ranges so long videos start at once and
  seek instantly.
- **Library viewer**: arrow keys, a slideshow (Space), a strip of the post's
  files, videos with seeking, and buttons for Open in Browse, Show in folder
  and Open with the default app.
- **Video previews in Browse**: video tiles get a play button and the viewer
  plays them straight from the site's media server; when the server is down
  it says so instead of waiting forever.
- **Zoom and full screen in both viewers**: pictures fit the window and can
  be zoomed with the mouse wheel (toward the pointer), + and -, or the bar
  at the bottom (Fit, actual size 1:1), moved by dragging, and switched with
  a double click. Full screen with the button or F; closing the viewer
  leaves full screen.
- **Back and forward in Browse**: a creator, then a post, then Back returns
  to the creator list exactly as it was, at the same spot, without loading it
  again. A trail under the link bar shows where you came from (creator names
  and post titles) and jumps back to any step; Alt+Left and Alt+Right and the
  mouse's back and forward buttons work too. Up to eight pages stay loaded.
- **Download again**: a download whose files were all there already says so
  ("Nothing new: all 6 files are already in your download folder") and offers
  to fetch them again, replacing them instead of adding numbered copies.
  Job cards count "already downloaded" files apart from other skipped ones.
- **Image viewer previews first**: the viewer shows the thumbnail at once and
  swaps in the full image when it arrives. When a media server is down (as
  Kemono's and Coomer's often are) the preview stays, with a note saying so,
  instead of an endless spinner and then an error.

### Changed

- **A much faster Library**: thumbnails are made 15 to 60 times faster in
  development builds and about a third faster in release builds (the image
  decoders now always run fully optimized; a 3000 px PNG takes about 0.1 s),
  more of them at once on processors with more cores, and all of them ahead
  in the background when the Library opens, so scrolling finds them ready.
  The viewer shows the cached thumbnail at once and the full image as soon
  as it is decoded, and decodes the images on both sides ahead, so moving on
  is instant. Full files are cached by the window (their address is their
  content hash).
- **Icons sit in the middle of their badges**: the icons were drawn as Nerd
  Font text, whose glyphs are wider than their monospace cell, placed
  differently each and snapped to pixel rows, so the icons in empty pages,
  help topics, settings sections and other badges looked unevenly placed
  (up to 2 px across and 1.5 px down). They are now drawn as SVG from the
  same font's outlines, each centered on its own shape, with the same look
  and size; every badge is centered to within half a pixel
  (`scripts/icon-paths.py`).
- **Creator pages show the whole banner**: the name and the service, id and
  date line moved below the banner instead of covering it; only the avatar
  overlaps its edge, and the banner is a little taller.
- **Browse keeps its place**: going to Downloads, Settings or any other page
  and back to Browse shows the same post or creator, scrolled where you left
  it, instead of starting over.
- **Pairing with the browser extension, redesigned**: Settings > Browser
  extension now says plainly whether a browser is connected ("Connected to
  Microsoft Edge", with a green light) and lists each paired browser by name
  with Connected or when it was last seen. Pairing is three numbered steps
  with a large code, a copy button and a countdown, and the page notices the
  new browser by itself and confirms it. Codes can be cancelled or renewed.
  Unpairing in the extension removes the browser here too.
- **Existing files are skipped by default**: "If a file already exists" now
  defaults to Skip instead of Keep both, so downloading a post again no longer
  fills folders with `name (1).png` copies. Settings still on the old default
  move over once; a choice you made yourself is kept. Skip never drops a
  different file that only shares a name with another in the same download:
  that one still gets a number.
- The settings search box has room below it, so results no longer sit right
  against it.

### Fixed

- **Files already in the folder were missing from the Library**: when a
  download found a file already there that the app had no record of (after
  clearing the history, say), it was skipped as already downloaded but not
  recorded, so the Library stayed empty. The app now compares that file with
  the post's: the same file is recorded and shows in the Library, a
  different one that only shares the name is skipped and left alone. The
  Library also reads the library again by itself when a download finishes,
  instead of only on opening or Refresh.
- Large images and videos in the viewer were cut off instead of fitting the
  window.
- **Previews did not show**: the window's content security policy only let in
  images from `img.pawchive.pw`, so full-size images in the viewer
  (`n1.pawchive.pw` and the other media servers) and every Kemono and Coomer
  thumbnail, icon and banner were blocked. All three sites' hosts are allowed
  now, and a test keeps every supported site in the policy.
- **Deleted files were never downloaded again**: the library remembered every
  file it had saved and skipped it forever, even after it was deleted from the
  folder (the job then said "0 of 999 done" and the only way out was clearing
  the history). Now a file counts as downloaded only while it is still where
  it was saved; deleted or moved files are fetched again by themselves. The
  library keeps its records, so a download drive that is only unplugged does
  not lose them.
- A tooltip could break the page for a moment when the element under it was
  removed (Svelte "state_unsafe_mutation").

### Security

- **Safer ZIP unpacking**: the ZIP library is updated from 2.6.1 to 9.7.3,
  which fixes three problems a crafted archive in a post could exploit while
  being unpacked: headers that disagree could bypass checks and overwrite
  files (critical), symlinks with endless targets could crash the app or use up
  its memory (high), and a truncated encrypted entry could skip its
  authentication check (medium). Building from source now needs Rust 1.88 or
  newer.
- **Safer post text**: HTML entities in post text, file names and Google
  Drive folders are decoded in one pass, so text that shows `&amp;lt;` is no
  longer turned into `<`, and tags are removed until none is left, so pieces
  like `<<b>script>` cannot form a new one. An entity with an impossible
  number (such as `&#99999999;`) no longer breaks the post view.

## [2.0.0] - 2026-11-19

The first public release, and the successor to
[KemonoDownloader](https://github.com/VoxDroid/KemonoDownloader): Pawchive,
Kemono and Coomer in one app, outside hosts and a lot of convenience. Versions
1.0.0 to 1.1.1 were private test builds; the changes since then are below.

### Added

- **Kemono and Coomer** next to Pawchive: links (old kemono.su and
  coomer.su ones too), creator search, recent posts, the watchlist and every
  download work on all three. A new `{site}` name token; the default folder
  template is now `{site}/{creator} ({service})/...` (the old default moves
  over by itself).
- **Outside hosts**: files posts share on Mega (files and folders,
  decrypted on this computer), Google Drive (files and folders), Dropbox,
  Pixeldrain, GoFile, MediaFire and direct links are downloaded with the
  post, or one link at a time from a post's Links tab.
- **Unpacking**: downloaded ZIP archives can be unpacked next to
  themselves, trying the passwords the post mentions.
- **Dead media servers**: before a Kemono or Coomer download starts, one
  tiny request checks the site's media server; when it does not answer, a
  dialog offers to cancel, download thumbnails instead, or queue the full
  files to retry later. During downloads such a server is noticed within
  seconds instead of waiting for the network, and skipped for a while.
- **Automatic retries** of failed files after a chosen time, up to three
  times.
- **Browser bridge**: a paired browser extension (coming soon) can hand
  downloads to the app (loopback only, off by default).
- **Portable mode**: with a `data` folder next to the program everything
  stays there; the portable zip ships with one.
- **Backup and restore** of settings, watchlist, favorites and history.
- **Read markers** for posts opened before.
- **Copied links**: optionally, links copied anywhere are offered for
  opening.
- **Privacy**: blur previews until pointed at, and notifications without
  titles or names.
- **Compact sidebar** (Ctrl+B) and tooltips that are never cut off.
- **Open in Browse** on every download, history entry, favorite and
  watched creator, to see where it came from again.
- **Settings search** (Ctrl+F).
- Help topics for all of the above.

### Fixed

- Recent posts never finished loading: the list restarted itself after
  every page and kept sending requests.
- The link bar's focus ring was cut off at the top of the window.

## [1.1.1] - 2026-11-18

### Fixed

- The link bar on the Browse page stuck flush against the top of the
  window while scrolling, which cut off its focus ring. It now floats a
  little below the edge, and what scrolls behind it fades out.

## [1.1.0] - 2026-11-18

### Added

- Creator search: type a name in the link bar to search every creator on
  Pawchive (fetched at most once a day), filtered by service and sorted by
  match, favorites, update date or name. Creator pages show linked accounts.
- Filters: only posts with chosen words, skip posts or files with others
  (title and tags, or also the text; plain words or `/regex/`), the newest
  N posts, and file types to keep or skip. Defaults in Settings > Filters,
  changeable per download with the new Filters button.
- Remove words such as `[HD]` from titles and file names.
- Links to Mega, Google Drive, Dropbox and other file hosts, and archive
  passwords, are listed on a post's new Links tab and saved to `links.txt`.
- Save comments (with nested replies) and a creator's announcements.
- Download window: start downloads only between two times.
- Downloads wait when the drive is nearly full instead of failing.
- The computer is kept awake while downloads run.
- When done: quit, sleep or shut down after the queue finishes, after a
  cancellable 60 second countdown.
- Retry all failed files at once and export the failed list.
- Statistics page with lifetime totals, monthly chart, top creators and
  files by kind, plus a check that finds deleted or moved files and
  downloads only those again.
- Per-creator watchlist options: folder, format and filters.
- Image viewer in the post view, with arrow keys and selection.
- Help topics for all of the above, and docs/COMPARISON.md.

### Fixed

- Typing in the link bar right after returning to Browse could be replaced
  by the previous link once its lookup finished.

## [1.0.2] - 2026-11-18

### Fixed

- On Linux and macOS, posts with long names in Japanese, Chinese or Korean
  failed with "File name too long": names were limited to 120 characters,
  but these systems allow 255 bytes and such characters take 3 bytes each.
  Names now stay within 200 bytes as well.

## [1.0.1] - 2026-11-18

### Fixed

- The app closed when a download that has to look up posts first was
  started: a whole creator, a selection from a creator or listing, a batch,
  "Download again" from history, favorites, new watchlist posts, and Pause
  all or Resume all from the tray. Background work now always runs on the
  app's own runtime, whatever thread starts it.
- Two transfers could write the same file at once when "Replace it" was
  chosen; a file name another running transfer is using is never reused.
- Files were matched case-sensitively when choosing names, so `A.png` and
  `a.png` could collide on Windows and macOS.
- A server answering with a web page (an error page, a login wall or a
  captive portal) could be saved as the file when no checksum was known.
- Byte ranges are always requested uncompressed, so resumed files cannot be
  corrupted by a compressing proxy.
- With a folder template that puts every post in one folder, each post's
  `content.txt` overwrote the previous one; text files now carry the post id
  in that case.
- Removing a running job kept its file names reserved until the app was
  restarted.
- A job removed, cancelled or cleared just before the app was closed hard
  could come back on the next start; queue changes are now saved at once.

### Changed

- A bug in a single download can no longer close the app: it fails that
  item with a short message instead. A crash report is written next to the
  log file, and the app points to it on the next start.
- Lost connections are waited out (for up to an hour) instead of using up
  the retries and failing the queue; the log says when the app is waiting.
- The download folder is checked before anything is queued, so a missing or
  read-only folder gives one clear message instead of a failure per file.
- Queuing the same download twice (a double click, the same batch again)
  points to the job already in the queue instead of downloading twice.
- A file another job has finished in the meantime is skipped when its turn
  comes, not downloaded again.
- One notification for a batch of downloads instead of one per job, sent
  without holding up the downloads.
- Large queues are saved incrementally: only jobs that changed are written,
  instead of the whole queue every few seconds.
- Progress shows while a creator is still being scanned, and archives show
  "Building archive" while they are written.
- Errors are explained in words (for example "Not on the server (HTTP 404)").
- Ctrl+V anywhere on the Browse page opens a pasted Pawchive link.
- Interface commands run off the window's thread, keeping the window smooth
  during database and file work.
- Opening paths from the interface is limited to folders, and the text
  import and export commands to text file types.

## [1.0.0] - 2026-11-18

The first version of the desktop app, a private test build.

### Added

- Browse: paste or drop links to posts, creators and searches; pick files with
  thumbnails, type filters, Shift-click ranges and "hide what I have"; load a
  creator's posts page by page with site search, date range and title filters.
- Downloads as separate files, one ZIP archive per post (ZIP64, optional
  parts), or thumbnails only.
- A Rust download engine: at most five transfers and one new request per
  second, shared site cooldowns on 429 and 503, retries with growing pauses,
  resumable `.part` files with HTTP Range, SHA-256 verification, duplicate
  skipping by content hash, relay links for preview-only files, thumbnail
  fallback, post text and metadata.
- Creator scans that start downloading while still scanning.
- Batch queue and URL import from text files; links passed on the command line
  or by a second launch open in the running app.
- Queue with pause, resume, cancel, retry, per-file retry and reordering,
  saved continuously so it survives crashes.
- History with CSV and JSON export, show in folder and download again.
- Watchlist with scheduled checks, notifications and automatic downloads.
- Favorites with notes, import and export.
- Tray icon, background running, taskbar progress, start at sign-in.
- Proxy support (system, none, custom HTTP/HTTPS/SOCKS5, Tor) and a speed limit.
- Update check that points to the official build on Ko-fi.
- Searchable help guide, live logs with a rotating log file.
- Nine languages, six themes plus Match system, accent colors, reduced motion,
  JetBrains Mono Nerd Font with icons from the font.
- Tests: Rust unit and integration tests against a mock Pawchive, Vitest unit
  and component tests, Playwright interface tests; CI on Windows, macOS and
  Linux.

[Unreleased]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.6.0...HEAD
[2.6.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.5.0...v2.6.0
[2.5.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.4.0...v2.5.0
[2.4.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.3.0...v2.4.0
[2.3.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.2.0...v2.3.0
[2.2.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.1.2...v2.2.0
[2.1.2]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.1.1...v2.1.2
[2.1.1]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.1.0...v2.1.1
[2.1.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v2.0.0...v2.1.0
[2.0.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v1.1.1...v2.0.0
[1.1.1]: https://github.com/VoxDroid/PawchiveDownloader/compare/v1.1.0...v1.1.1
[1.1.0]: https://github.com/VoxDroid/PawchiveDownloader/compare/v1.0.2...v1.1.0
[1.0.2]: https://github.com/VoxDroid/PawchiveDownloader/compare/v1.0.1...v1.0.2
[1.0.1]: https://github.com/VoxDroid/PawchiveDownloader/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/VoxDroid/PawchiveDownloader/releases/tag/v1.0.0
