# The website

The project's site on GitHub Pages: a home page and a guide in the app's nine languages, with a live demo of the real interface. (Its short film is off until it is made anew: `SHOW_FILM` in `build.mjs`.)

## Build it

From the repository root:

```sh
pnpm install
node site/build.mjs
```

The pages land in `site/dist`. The build also makes the live demo by running `vite build --mode demo`, which uses the app's demo data and never contacts the real sites.

## What's where

- `content/` holds the words, one file per language. `en.json` is the source.
- `static/` holds the stylesheet, the script and the icons. The colors come from the app itself: the build puts the app's own look and theme colors in front of the stylesheet, so the site changes with the app.
- `media/` holds the screenshots and the film, made with the tools in `media-tools/`. `media-tools/README.md` says what to install and what to run to make them again.
- `media-tools/shots.mjs` takes the screenshots from the demo, in every language and look.
- `media-tools/cards.mjs` draws the link previews (`static/og.png` and `assets/social-preview.png`).
- `media-tools/film/` makes the film: `footage.mjs` records the demo, `stage.html` draws the intro and outro, `audio/` writes the music and sounds, `voice/` speaks the text, and `assemble.py` puts it together.
