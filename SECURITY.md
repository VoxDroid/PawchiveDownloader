# Security Policy

## Supported versions

Security fixes go into the latest version only. Please keep the app up to
date; the About page tells you when a newer version exists.

| Version        | Supported |
| -------------- | --------- |
| Latest version | Yes       |
| Older versions | No        |

## Reporting a vulnerability

Please report vulnerabilities privately, never in a public issue.

- **GitHub**: on the repository's
  [Security tab](https://github.com/VoxDroid/PawchiveDownloader/security/advisories/new),
  choose **Report a vulnerability**. Only the maintainers can see it.
- **Email**: [izeno.contact@gmail.com](mailto:izeno.contact@gmail.com).

Include the app version (About page), your operating system, steps to
reproduce, and what an attacker could achieve. You will get an answer within a
week, and credit in the changelog if you want it.

## What the app does to stay safe

- **Contained file names.** Every name that comes from the site is cleaned:
  `..`, absolute paths, reserved Windows names, control and direction
  characters and shortcut extensions are removed or neutralised, so a file can
  never be written outside the download folder or disguise its type.
- **Verified files.** Files from Pawchive, Kemono and Coomer are checked against
  the SHA-256 checksum in their address before they get their real name.
- **No HTML rendering.** Post bodies are shown as plain text; the interface
  never injects HTML from the site.
- **Narrow network access.** Only the Rust side reaches the internet: the three
  sites (Pawchive, Kemono and Coomer), the hosts of outside links you choose to
  download, and GitHub's API for the update check. Media server addresses from
  the sites' API are accepted only on the sites' own hosts over HTTPS. Links to
  this computer or the local network are refused, also when a server on the
  internet redirects there. A name is judged as it is written, not by the
  address it leads to.
- **Pictures through the core.** The window is not allowed to load anything from
  the internet. The app fetches previews and videos of the sites for it, through
  the proxy or Tor you set.
- **Tight interface permissions.** The webview has a strict Content Security
  Policy and only the Tauri permissions it needs (dialogs, opening links and
  folders, notifications, the buttons of its own title bar).
- **Nothing installed behind your back.** The update check only reports a new
  version; it never downloads or runs anything.

## Scope

In scope: the app (desktop and Android) and its build files in this
repository. Out of
scope: Pawchive itself, the browser extension (report those in
[its repository](https://github.com/VoxDroid/PawchiveDownloader-BrowserExtension/security)), and issues that need an already
compromised computer. Problems with the bridge between the two belong here.
