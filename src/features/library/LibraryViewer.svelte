<script module lang="ts">
  import type { MediaFile, MediaPost } from '../../lib/types';
  export interface ViewerItem {
    file: MediaFile;
    post: MediaPost;
  }
</script>

<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { fade } from 'svelte/transition';
  import { api, on } from '../../lib/api';
  import { mediaSrc, whileShown } from '../../lib/media';
  import {
    LONG_VIDEO,
    SLIDE_SECONDS,
    drawn,
    noteComic,
    notePlaying,
    noteSlides,
    noteVideo,
    readPlaying,
    readSlides,
    videoPlace,
  } from '../../lib/resume';
  import { tagNames } from '../../lib/tags';
  import { pageUrls } from '../../lib/urls';
  import { tagsShown } from '../../ui/state/addons.svelte';
  import { app, fmt, isAndroid, t } from '../../ui/state/app.svelte';
  import { Viewing } from '../../ui/state/viewing.svelte';
  import { swipes } from '../../ui/actions/swipe';
  import { closeOnBack } from '../../ui/state/back';
  import { describeError } from '../../ui/state/errors';
  import { openLink } from '../../ui/state/router.svelte';
  import { toast } from '../../ui/state/toasts.svelte';
  import { inOtherDialog, keepTab, onButton, takeFocus } from '../../ui/actions/focus';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import ZoomImage from '../../ui/components/ZoomImage.svelte';
  import FullscreenButton from '../../ui/components/FullscreenButton.svelte';
  import Button from '../../ui/components/Button.svelte';
  import Chip from '../../ui/components/Chip.svelte';
  import Segmented from '../../ui/components/Segmented.svelte';

  interface Props {
    items: ViewerItem[];
    /** Index into `items` of the one shown, or null when closed. */
    index: number | null;
    onindex: (index: number | null) => void;
  }

  let { items, index, onindex }: Props = $props();

  /** What J and L skip. */
  const SKIP = 10;
  const item = $derived(index === null ? null : items[index]!);
  const file = $derived(item?.file ?? null);
  const src = $derived(file ? mediaSrc(file) : '');
  let loading = $state(true);
  let failed = $state(false);
  let playing = $state(false);
  let box = $state<HTMLDivElement>();
  let video = $state<HTMLVideoElement>();

  $effect(() => {
    void src;
    loading = true;
    failed = false;
  });

  /** The files of the post on show, for the strip at the bottom. */
  const strip = $derived.by(() => {
    // They stand together: no need to go through all of a large library.
    const same = (i: number) => items[i]?.post.key === item!.post.key;
    let [from, to] = [index!, index!];
    while (same(from - 1)) from -= 1;
    while (same(to + 1)) to += 1;
    return items.slice(from, to + 1).map((i, n) => ({ ...i, at: from + n }));
  });

  // How long a picture stays in the slideshow, and in which order they come.
  let slides = $state(readSlides());
  $effect(() => noteSlides(slides));
  /** Those of the shuffled round that have not been on show. */
  let bag: number[] = [];
  const advance = () => {
    if (slides.shuffle) onindex(drawn(bag, items.length, index!));
    else step(1);
  };

  // A comic goes on where it was left (unless it is shuffled through).
  $effect(() => {
    if (!item || item.file.kind !== 'image' || (playing && slides.shuffle)) return;
    const pictures = strip.filter((s) => s.file.kind === 'image');
    const at = pictures.findIndex((s) => s.file.path === item.file.path);
    noteComic(item.post.key, item.file.path, at, pictures.length);
  });

  // Videos: how loud and how fast, and where a long one was left.
  function played(node: HTMLVideoElement) {
    const { volume, muted, speed } = readPlaying();
    Object.assign(node, { volume, muted, defaultPlaybackRate: speed, playbackRate: speed });
  }
  // (Of the video on show: what one that was taken off tells is not heard.)
  const keepPlaying = () =>
    notePlaying({ volume: video!.volume, muted: video!.muted, speed: video!.playbackRate });
  /** The second the video on show went on from. */
  let resumed = $state<number | null>(null);
  /** The second last noted: not every one is written down. */
  let noted = 0;
  $effect(() => {
    void src;
    resumed = null;
    noted = 0;
  });
  // (A closing viewer fades: its video still plays then, with no file.)
  function known() {
    if (!file) return;
    const at = videoPlace(file.hash);
    if (!at || !(video!.duration >= LONG_VIDEO) || at >= video!.duration) return;
    video!.currentTime = noted = at;
    resumed = at;
  }
  function progress() {
    if (!file || Math.abs(video!.currentTime - noted) < 3) return;
    noted = video!.currentTime;
    noteVideo(file.hash, noted, video!.duration);
  }
  function startOver() {
    video!.currentTime = 0;
    resumed = null;
  }
  /** `1:02:03`, or `2:03`. */
  const clock = (seconds: number) => {
    const two = (n: number) => String(n).padStart(2, '0');
    const [h, m, s] = [seconds / 3600, (seconds / 60) % 60, seconds % 60].map(Math.floor);
    return h ? `${h}:${two(m!)}:${two(s!)}` : `${m}:${two(s!)}`;
  };

  /** A key for the video on show; false when it is none of these. */
  function videoKey(e: KeyboardEvent, v: HTMLVideoElement): boolean {
    const key = e.shiftKey && e.key.startsWith('Arrow') ? `Shift+${e.key}` : e.key.toLowerCase();
    const skip = { j: -SKIP, l: SKIP, 'Shift+ArrowLeft': -SKIP, 'Shift+ArrowRight': SKIP }[key];
    const louder = { arrowup: 0.1, arrowdown: -0.1 }[key];
    if (skip) v.currentTime = Math.max(0, v.currentTime + skip);
    else if (louder) {
      v.volume = Math.min(1, Math.max(0, Math.round((v.volume + louder) * 10) / 10));
      if (louder > 0) v.muted = false;
    } else if (key === 'm') v.muted = !v.muted;
    else if (key === 'home') v.currentTime = 0;
    else return false;
    return true;
  }

  /** A swiped picture is followed by the next one from the same side. */
  let from = $state(0);
  function step(delta: number, side = 0) {
    from = side;
    onindex((index! + delta + items.length) % items.length);
  }
  const close = () => {
    playing = false;
    onindex(null);
  };

  // Back closes the viewer, not the Library under it.
  const shown = $derived(index !== null);
  $effect(() => {
    if (shown) return untrack(() => closeOnBack(close));
  });

  // The keys belong to the viewer while it is open, not to the page under it.
  $effect(() => {
    if (shown && box) return takeFocus(box);
  });

  // The images on both sides are fetched and decoded ahead, so moving on is
  // instant either way.
  $effect(() => {
    if (index === null || items.length < 2) return;
    for (const delta of [1, -1]) {
      const near = items[(index + delta + items.length) % items.length]?.file;
      if (near?.kind !== 'image') continue;
      const img = new Image();
      img.src = mediaSrc(near);
      // On a phone it is only fetched: decoded, three would fill its memory.
      if (!isAndroid()) void img.decode().catch(() => undefined);
    }
  });

  // The tags the computer found in the picture on show and the ones beside it.
  let tags = $state.raw<Record<string, string[]>>({});
  onMount(() => {
    // (The same event tells of new tags.)
    const off = on('library-words', () => (tags = {}));
    return () => void off.then((stop) => stop());
  });
  $effect(() => {
    if (index === null || !tagsShown()) return;
    const near = [index - 1, index, index + 1].map(
      (i) => items[(i + items.length) % items.length]!.file,
    );
    const ids = [...new Set(near.filter((f) => f.kind === 'image').map((f) => f.hash))];
    const asked = ids.filter((id) => !(id in tags));
    if (!asked.length) return;
    api.aiTags(asked).then(
      (more) =>
        (tags = { ...tags, ...Object.fromEntries(asked.map((id) => [id, more[id] ?? []])) }),
      () => undefined,
    );
  });
  const computer = $derived(
    file?.kind === 'image' && tagsShown() ? tagNames(tags[file.hash] ?? [], app.locale) : [],
  );

  // Slideshow: images move on by themselves; videos play to their end, and
  // one that cannot be played moves on like an image.
  $effect(() => {
    if (!playing || !file || loading || (file.kind === 'video' && !failed)) return;
    const timer = setTimeout(advance, slides.seconds * 1000);
    return () => clearTimeout(timer);
  });

  const view = new Viewing(
    () => box,
    () => playing || file?.kind === 'video',
  );
  const touch = { onswipe: (way: number) => step(way, way), ondown: close, ontap: view.toggle };

  function onkeydown(e: KeyboardEvent) {
    // (A control in the viewer that has used the arrows keeps them.)
    if (!box?.checkVisibility() || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
    if (inOtherDialog(box, e)) return;
    if (e.key === 'Tab') {
      view.wake();
      keepTab(box, e);
      e.stopPropagation();
      return;
    }
    if (e.key === 'Escape') close();
    else if (file?.kind === 'video' && video && !failed && videoKey(e, video)) view.wake();
    else if (e.key === 'ArrowRight') step(1);
    else if (e.key === 'ArrowLeft') step(-1);
    else if (e.key === ' ' && !onButton(e)) {
      // (One that cannot be played has only the slideshow to stop.)
      if (file?.kind === 'video' && video && !failed) {
        if (video.paused) void video.play();
        else video.pause();
      } else playing = !playing;
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }

  // The strip goes along with the picture on show.
  $effect(() => {
    void file?.path;
    const thumb = box?.querySelector('.strip .on');
    thumb?.scrollIntoView({ block: 'nearest', inline: 'center' });
  });

  async function run(action: () => Promise<unknown>) {
    try {
      await action();
    } catch (e) {
      toast(describeError(e), 'error');
    }
  }
</script>

<svelte:window {onkeydown} />

{#if item && file}
  <div
    bind:this={box}
    class="viewer viewing"
    class:full={view.full}
    class:bare={view.bare}
    onpointermove={view.onpointermove}
    role="dialog"
    aria-modal="true"
    aria-label={file.name}
    tabindex="-1"
    transition:fade={{ duration: 140 }}
  >
    <button class="scrim" aria-label={t('common.close')} tabindex="-1" onclick={close}></button>
    <header>
      <div class="what">
        <span class="name truncate selectable">{file.name}</span>
        <span class="where truncate">
          {`${item.post.title}, ${item.post.creatorName}, ${fmt.bytes(file.size)}`}
        </span>
      </div>
      <span class="count mono-num">{index! + 1} / {items.length}</span>
      {#if file.kind === 'image' || failed}
        <IconButton
          icon={playing ? 'pause' : 'play'}
          label={playing ? t('library.stopSlideshow') : t('library.slideshow')}
          onclick={() => (playing = !playing)}
        />
      {/if}
      {#if item.post.creatorId && item.post.postId}
        <IconButton
          icon="compass"
          label={t('common.openInBrowse')}
          onclick={() => {
            const url = pageUrls.post(item.post.service, item.post.creatorId, item.post.postId);
            close();
            openLink(url);
          }}
        />
      {/if}
      <IconButton
        icon="folderOpen"
        label={t('library.showFolder')}
        onclick={() => run(() => api.revealPath(file.archive ?? file.path))}
      />
      <IconButton
        icon="external"
        label={t('library.openWith')}
        onclick={() => run(() => api.openMedia(file.hash))}
      />
      <FullscreenButton />
      <IconButton icon="close" label={t('common.close')} tipSide="left" onclick={close} />
    </header>

    <div class="stage" class:slide={from !== 0} style:--from={from}>
      {#if items.length > 1}
        <button class="nav prev" aria-label={t('lightbox.previous')} onclick={() => step(-1)}>
          <Icon name="chevronLeft" size={26} />
        </button>
      {/if}
      {#key src}
        {#if file.kind === 'image'}
          {#if loading}
            <!-- The cached thumbnail at once, until the full image is ready. -->
            <img class="instant" src={mediaSrc(file, true)} alt="" aria-hidden="true" />
          {/if}
          <ZoomImage
            {src}
            alt={file.name}
            onload={() => (loading = false)}
            onerror={() => {
              loading = false;
              failed = true;
            }}
            fill={view.full}
            {...touch}
          />
        {:else}
          <!-- svelte-ignore a11y_media_has_caption, a11y_autoplay -->
          <video
            bind:this={video}
            use:swipes={touch}
            use:played
            {src}
            controls={!failed}
            autoplay
            playsinline
            class:hidden={loading}
            class:broken={failed}
            onloadedmetadata={whileShown(known)}
            onloadeddata={whileShown(() => (loading = false))}
            ontimeupdate={whileShown(progress)}
            onvolumechange={whileShown(keepPlaying)}
            onratechange={whileShown(keepPlaying)}
            onended={whileShown(() => {
              noteVideo(file.hash, video!.duration, video!.duration);
              if (playing) advance();
            })}
            onerror={whileShown(() => {
              loading = false;
              failed = true;
            })}
          ></video>
        {/if}
      {/key}
      {#if loading && file.kind === 'video'}<span class="state"><Spinner /></span>{/if}
      {#if failed}
        <span class="state failed">
          {file.kind === 'video' ? t('library.videoFailed') : t('lightbox.failed')}
          <button class="open" onclick={() => run(() => api.openMedia(file.hash))}>
            <Icon name="external" />{t('library.openWith')}
          </button>
        </span>
      {/if}
      {#if items.length > 1}
        <button class="nav next" aria-label={t('lightbox.next')} onclick={() => step(1)}>
          <Icon name="chevronRight" size={26} />
        </button>
      {/if}
    </div>

    <div class="under">
      {#if resumed !== null && file.kind === 'video' && !failed}
        <div class="resumed" role="status">
          <span>{t('library.continuedAt', { time: clock(resumed) })}</span>
          <Button size="sm" icon="restore" onclick={startOver}>{t('library.startOver')}</Button>
        </div>
      {/if}
      {#if playing}
        <div class="slides">
          <Segmented
            label={t('library.slideSpeed')}
            size="sm"
            value={slides.seconds}
            onchange={(seconds) => (slides = { ...slides, seconds })}
            options={SLIDE_SECONDS.map((s) => ({
              value: s,
              label: t('library.seconds', { count: s }),
            }))}
          />
          <Chip
            label={t('library.shuffle')}
            active={slides.shuffle}
            onclick={() => (slides = { ...slides, shuffle: !slides.shuffle })}
          />
        </div>
      {/if}
      {#if computer.length}
        <div class="found" role="group" aria-labelledby="found-label">
          <strong id="found-label">{t('library.foundByComputer')}</strong>
          <span>{computer.join(', ')}</span>
        </div>
      {/if}
      {#if strip.length > 1}
        <div class="strip" role="group" aria-label={item.post.title}>
          {#each strip as s (s.file.path)}
            <button
              class="thumb"
              class:on={s.file.path === file.path}
              aria-current={s.file.path === file.path}
              aria-label={s.file.name}
              onclick={() => onindex(s.at)}
            >
              {#if s.file.kind === 'image'}
                <img src={mediaSrc(s.file, true)} alt="" loading="lazy" />
              {:else}
                <Icon name="video" />
              {/if}
            </button>
          {/each}
        </div>
      {/if}
      {#if items.length > 1}
        <!-- Phones: the buttons sit under the picture, which keeps the width. -->
        <div class="pager">
          <button class="page" aria-label={t('lightbox.previous')} onclick={() => step(-1)}>
            <Icon name="chevronLeft" size={24} />
          </button>
          <button class="page" aria-label={t('lightbox.next')} onclick={() => step(1)}>
            <Icon name="chevronRight" size={24} />
          </button>
        </div>
      {/if}
      <footer class="faint">
        {t('library.keys')}
        {#if file.kind === 'video'}<br />{t('library.videoKeys')}{/if}
      </footer>
    </div>
  </div>
{/if}

<style>
  .viewer {
    position: fixed;
    inset: var(--frame-h) 0 0;
    z-index: 100;
    display: grid;
    grid-template-rows: auto 1fr auto;
    /* One column as wide as the screen: a long file name in the header
       would otherwise widen it, and the picture with it, past the edge. */
    grid-template-columns: minmax(0, 1fr);
    color: #fff;
  }
  .scrim {
    position: absolute;
    inset: 0;
    border: 0;
    background: #08070c;
    cursor: zoom-out;
  }
  header,
  .stage,
  .under {
    position: relative;
  }
  header {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 10px 14px;
  }
  .what {
    display: grid;
    gap: 1px;
    flex: 1;
    min-width: 0;
  }
  .name {
    font-weight: 600;
  }
  /* A small window: the name over the buttons, not squeezed out by them. */
  @media (max-width: 640px) {
    header {
      flex-wrap: wrap;
    }
    .what {
      flex: 1 0 100%;
    }
    .count {
      margin-right: auto;
    }
  }
  .where {
    font-size: var(--fs-xs);
    opacity: 0.7;
  }
  .count {
    font-size: var(--fs-sm);
    opacity: 0.75;
    margin-right: 6px;
  }
  .stage {
    display: grid;
    /* One cell as big as the space left, so the picture can fit inside it. */
    grid-template: minmax(0, 1fr) / minmax(0, 1fr);
    place-items: center;
    min-height: 0;
    padding: 0 64px;
    pointer-events: none;
  }
  .stage > * {
    pointer-events: auto;
  }
  video {
    max-width: 100%;
    max-height: 100%;
    border-radius: 6px;
    background: #000;
    box-shadow: var(--shadow-lg);
  }
  .hidden {
    visibility: hidden;
  }
  /* Only what is said about it shows; it still takes a swipe. */
  .broken {
    opacity: 0;
  }
  .instant {
    position: absolute;
    inset: 0 64px;
    width: calc(100% - 128px);
    height: 100%;
    object-fit: contain;
    filter: blur(1.5px);
    opacity: 0.9;
    pointer-events: none;
  }
  .state {
    position: absolute;
  }
  .failed {
    display: grid;
    justify-items: center;
    gap: 12px;
    opacity: 0.85;
  }
  .open {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 32px;
    padding: 0 12px;
    border-radius: 99px;
    border: 1px solid rgb(255 255 255 / 0.3);
    background: rgb(255 255 255 / 0.08);
    color: #fff;
  }
  .nav {
    position: absolute;
    top: 50%;
    z-index: 1;
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    margin-top: -22px;
    border-radius: 50%;
    border: 0;
    background: rgb(255 255 255 / 0.08);
    color: #fff;
  }
  .nav:hover {
    background: rgb(255 255 255 / 0.18);
  }
  .prev {
    left: 12px;
  }
  .next {
    right: 12px;
  }
  /* What the computer found: to read only. Many, or large letters, scroll. */
  .found {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 2px 10px;
    max-height: min(4.8em, 12vh);
    overflow-y: auto;
    padding: 8px 14px 0;
    font-size: var(--fs-sm);
    text-align: center;
    overflow-wrap: anywhere;
  }
  .slides,
  .resumed {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: 8px 14px;
    padding: 10px 14px 0;
    font-size: var(--fs-sm);
    text-align: center;
  }
  .slides :global(.segmented) {
    min-width: min(240px, 100%);
  }
  .strip {
    display: flex;
    gap: 6px;
    padding: 10px 14px 0;
    overflow-x: auto;
  }
  .thumb {
    flex: none;
    display: grid;
    place-items: center;
    width: 52px;
    height: 52px;
    padding: 0;
    overflow: hidden;
    border-radius: 6px;
    border: 2px solid transparent;
    background: rgb(255 255 255 / 0.08);
    color: #fff;
    opacity: 0.6;
    transition:
      opacity var(--dur-fast) var(--ease),
      border-color var(--dur-fast) var(--ease);
  }
  /* Centered while they fit; once they scroll, the first ones stay
     reachable (justify-content: center would cut them off). */
  .thumb:first-child {
    margin-left: auto;
  }
  .thumb:last-child {
    margin-right: auto;
  }
  .thumb:hover {
    opacity: 1;
  }
  .thumb.on {
    opacity: 1;
    border-color: var(--second, var(--accent));
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  footer {
    padding: 8px 14px 12px;
    text-align: center;
    font-size: var(--fs-xs);
  }
  /* A narrow window has not the height for both: the tags are about this
     picture, the keys can be read in a wider one. */
  @media (max-width: 640px) {
    .found ~ footer,
    .slides ~ footer,
    .resumed ~ footer {
      display: none;
    }
  }
  /* The keys mean nothing on a touch screen. */
  @media (hover: none) {
    footer {
      display: none;
    }
  }
  .pager {
    display: none;
  }
  /* Phones: the picture takes the whole width, the buttons go under it. */
  @media (max-width: 760px) {
    .stage {
      padding: 0;
    }
    .stage .nav {
      display: none;
    }
    .pager {
      display: flex;
      justify-content: center;
      gap: 48px;
      padding: 8px 14px 10px;
    }
    .page {
      display: grid;
      place-items: center;
      width: 48px;
      height: 44px;
      border-radius: 99px;
      border: 1px solid rgb(255 255 255 / 0.14);
      background: rgb(255 255 255 / 0.08);
      color: #fff;
    }
    .page:active {
      background: rgb(255 255 255 / 0.18);
    }
  }
</style>
