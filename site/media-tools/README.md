# Remaking the site's pictures and film

Everything in `site/media/` comes from the scripts in this folder: the
screenshots of the demo, and the film with its music, clicks and voice-over.
This page says what to install and what to run, in order.

The screenshots and the film's footage are recorded in Playwright's Chromium,
so the scripts work on Windows, macOS and Linux. The commands below are
written for a POSIX shell (Git Bash on Windows) and say `python3`; use
`python` where that is its name.

## What to install

- Node and pnpm, as in `site/README.md`, and Playwright's Chromium:
  `pnpm exec playwright install chromium`.
- ffmpeg (with libx264 and libwebp, as the usual builds have). It takes the
  recorded pictures and puts the film together.
- For the music, [FluidSynth](https://github.com/FluidSynth/fluidsynth/releases)
  and the FluidR3 GM soundfont (MIT; the `fluid-soundfont-gm` package on Debian
  and Ubuntu). `music.py` expects `fluidsynth` on the `PATH` and the soundfont
  at `/usr/share/sounds/sf2/FluidR3_GM.sf2`; elsewhere, point the `FLUIDSYNTH`
  and `SOUNDFONT` variables at them.
- Python with numpy.
- Only for the voice-over, Python 3.12 (kokoro-onnx may not install on newer
  versions) with:

  ```sh
  pip install kokoro-onnx==0.6.1 "misaki[ja,zh]" soundfile
  # the dictionary Japanese needs, a large download:
  python3 -m unidic download
  ```

## The voice model (download it yourself)

The voice-over uses Kokoro v1.0, run locally through kokoro-onnx. The model
files are big (the main one is about 310 MB), so they are not in this
repository. Get them from the kokoro-onnx release called **model files v1.0**
(tag `model-files-v1.0`):

https://github.com/thewh1teagle/kokoro-onnx/releases/tag/model-files-v1.0

Download `kokoro-v1.0.onnx` and `voices-v1.0.bin` into a folder outside the
repository, for example `~/kokoro`, and point `KOKORO_DIR` at it. The
smaller fp16 and int8 versions in the same release were not tried.

The Kokoro weights are Apache-2.0 (see the Kokoro-82M model's own page on
Hugging Face). The voice used for each language is listed in
`site/media/film/voice.json`. Kokoro has no German, Russian or Korean voice,
so those languages get captions only.

## Run order

Work files (frames, recordings, sounds) go to `site/.media-work/`, which git
ignores. Run everything from the repository root.

1. Build the site. The scripts drive the demo from `site/dist/demo`, which
   uses demo data and never touches the real sites.

   ```sh
   node site/build.mjs
   ```

2. Screenshots, in every language or the ones you name. This one needs only
   Node and Playwright's Chromium (`pnpm exec playwright install chromium`)
   and runs on any system; it serves the demo itself. `ONLY=looks`,
   `ONLY=layouts` and `ONLY=phones` redo one kind.

   ```sh
   node site/media-tools/shots.mjs [en ja ...]
   ```

   `extension.webp` shows the browser extension and is taken in its
   repository, once per language, then cut to the right 1120 of its 1440
   pixels (at twice the size):

   ```sh
   pnpm build
   PDL_LANG=ja PDL_SCALE=2 PDL_SHOTS_DIR=/tmp/ja node scripts/screenshots.mjs
   ```

   The link previews use those pictures. Give the extension's checkout to
   draw its preview too.

   ```sh
   node site/media-tools/cards.mjs [../PawchiveDownloader-BrowserExtension]
   ```

3. The film's footage, intro and outro included. The steps of the tour are in
   `film/tour.mjs`, and `film/stage.html` draws what is around the app: the
   intro, the outro, the pointer and the click marks. The recorder holds the
   clock and takes one picture per frame, so the motion is even on a slow
   computer too. It takes a few minutes.

   ```sh
   node site/media-tools/film/footage.mjs
   ```

   `--dry` saves a picture at each step instead of recording, which is the
   quick way to check a changed tour. `--only layouts,looks` records just
   those parts again (not when the change makes the film longer or shorter).

4. The music and the click sounds, then a check of their levels.

   ```sh
   python3 site/media-tools/film/audio/music.py
   python3 site/media-tools/film/audio/sfx.py
   python3 site/media-tools/film/audio/check_audio.py
   ```

5. Put the film together. This writes `site/media/film/film.mp4`,
   `poster.webp` and `film.json` (the chapter and caption times).

   ```sh
   python3 site/media-tools/film/assemble.py site/.media-work/film
   ```

6. The voice-over, once per voiced language, with that language's voice from
   `voice.json`. Each run writes `site/media/film/film-<lang>.mp4`. It reads
   the words from `film.cues` in `site/content/<lang>.json` (or from a file
   given with `--text`) and speeds a line up a little when it would run into
   the next one.

   ```sh
   KOKORO_DIR=~/kokoro python3 site/media-tools/film/voice/narrate.py en af_heart
   KOKORO_DIR=~/kokoro python3 site/media-tools/film/voice/narrate.py ja jf_alpha
   # zh_CN zf_xiaoxiao, es ef_dora, fr ff_siwis, pt_BR pf_dora
   ```

   `voice/cue.py` speaks a single line, handy for trying a voice.

7. Build the site again. The build makes the captions for all nine
   languages from `film.json` and each language's `film.cues`, so changing a
   caption only needs this step (and step 6 for voiced languages).

If you change the tour, the times in `film.json` change with it, and the
voice-over has to be made again for every voiced language.
