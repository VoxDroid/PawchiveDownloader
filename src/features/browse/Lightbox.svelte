<script lang="ts">
  import { siteSrc, whileShown } from '../../lib/media';
  import { untrack } from 'svelte';
  import { fade } from 'svelte/transition';
  import { openUrl } from '../../lib/api';
  import type { PostFile } from '../../lib/types';
  import { inOtherDialog, keepTab, onButton, takeFocus } from '../../ui/actions/focus';
  import { t } from '../../ui/state/app.svelte';
  import { Viewing } from '../../ui/state/viewing.svelte';
  import { swipes } from '../../ui/actions/swipe';
  import { closeOnBack } from '../../ui/state/back';
  import Icon from '../../ui/components/Icon.svelte';
  import IconButton from '../../ui/components/IconButton.svelte';
  import Spinner from '../../ui/components/Spinner.svelte';
  import FullscreenButton from '../../ui/components/FullscreenButton.svelte';
  import ZoomImage from '../../ui/components/ZoomImage.svelte';

  interface Props {
    /** Images that can be shown, in order. */
    files: PostFile[];
    /** Index into `files` of the one shown, or null when closed. */
    index: number | null;
    /** The files picked; without it nothing can be picked. */
    selected?: Set<number>;
    onindex: (index: number | null) => void;
    ontoggle?: (fileIndex: number) => void;
  }

  let { files, index, selected, onindex, ontoggle }: Props = $props();

  const file = $derived(index === null ? null : (files[index] ?? null));

  // Back closes the viewer, not the post under it.
  const shown = $derived(index !== null);
  $effect(() => {
    if (shown) return untrack(() => closeOnBack(() => onindex(null)));
  });
  // The full image when the site has it. The thumbnail shows at once and
  // the full image replaces it once it arrives; when the media server is
  // down the thumbnail simply stays, with a note saying so.
  const full = $derived(
    file && file.category === 'image' && file.url && !file.previewOnly ? file.url : null,
  );
  /** A video plays from the site, fetched by the app (see siteSrc). */
  const clip = $derived(
    file && file.category === 'video' && file.url && !file.previewOnly ? file.url : null,
  );
  /** Never beside a video: its failing would then wait on a picture. */
  const thumb = $derived(clip ? null : (file?.thumbnailUrl ?? null));
  type Load = 'loading' | 'ready' | 'failed';
  let fullState = $state<Load>('loading');
  let thumbState = $state<Load>('loading');

  $effect(() => {
    void file;
    fullState = full || clip ? 'loading' : 'failed';
    thumbState = thumb ? 'loading' : 'failed';
  });

  const showFull = $derived(!!(full || clip) && fullState === 'ready');
  const showThumb = $derived(!showFull && !!thumb && thumbState === 'ready');
  const waiting = $derived(
    !showFull && !showThumb && (fullState === 'loading' || thumbState === 'loading'),
  );
  const failed = $derived(fullState === 'failed' && thumbState === 'failed');
  /** Still fetching the full image over a preview already shown. */
  const upgrading = $derived(showThumb && !!full && fullState === 'loading');
  const thumbOnly = $derived(showThumb && !!full && fullState === 'failed');

  /** A swiped picture is followed by the next one from the same side. */
  let from = $state(0);
  function step(delta: number, side = 0) {
    from = side;
    onindex((index! + delta + files.length) % files.length);
  }

  let box = $state<HTMLDivElement>();
  const open = $derived(Boolean(file && (full || thumb || clip)));

  $effect(() => {
    if (open && box) return takeFocus(box);
  });

  const view = new Viewing(
    () => box,
    () => !!clip,
  );
  const touch = {
    onswipe: (way: number) => step(way, way),
    ondown: () => onindex(null),
    ontap: view.toggle,
  };

  function onkeydown(e: KeyboardEvent) {
    // Browse keeps pages loaded out of sight; a viewer there has no say.
    if (!file || !box?.checkVisibility() || e.altKey || e.ctrlKey || e.metaKey) return;
    if (inOtherDialog(box, e)) return;
    if (e.key === 'Tab') {
      view.wake();
      keepTab(box, e);
      e.stopPropagation();
      return;
    }
    if (e.key === 'Escape') onindex(null);
    else if (e.key === 'ArrowRight') step(1);
    else if (e.key === 'ArrowLeft') step(-1);
    else if (e.key === ' ' && !onButton(e)) {
      e.preventDefault();
      ontoggle?.(file.index);
    } else return;
    e.stopPropagation();
  }
</script>

<svelte:window {onkeydown} />

{#if file && (full || thumb || clip)}
  <div
    bind:this={box}
    class="lightbox viewing"
    class:full={view.full}
    class:bare={view.bare}
    onpointermove={view.onpointermove}
    role="dialog"
    aria-modal="true"
    aria-label={file.name}
    tabindex="-1"
    transition:fade={{ duration: 140 }}
  >
    <button class="scrim" aria-label={t('common.close')} tabindex="-1" onclick={() => onindex(null)}
    ></button>
    <header>
      <span class="name truncate selectable">{file.name}</span>
      <span class="count mono-num">{index! + 1} / {files.length}</span>
      {#if selected}
        {@const on = selected.has(file.index)}
        <button class="pick" class:on aria-pressed={on} onclick={() => ontoggle?.(file.index)}>
          <Icon name={on ? 'checkCircle' : 'plus'} />
          {on ? t('lightbox.selected') : t('lightbox.select')}
        </button>
      {/if}
      {#if file.url ?? file.thumbnailUrl}
        <IconButton
          icon="external"
          label={t('file.open')}
          onclick={() => openUrl((file.url ?? file.thumbnailUrl) as string)}
        />
      {/if}
      <FullscreenButton />
      <IconButton
        icon="close"
        label={t('common.close')}
        tipSide="left"
        onclick={() => onindex(null)}
      />
    </header>
    <div class="stage" class:slide={from !== 0} style:--from={from}>
      {#if files.length > 1}
        <button class="nav prev" aria-label={t('lightbox.previous')} onclick={() => step(-1)}>
          <Icon name="chevronLeft" size={26} />
        </button>
      {/if}
      {#key file.index}
        {#if clip}
          <!-- svelte-ignore a11y_media_has_caption, a11y_autoplay -->
          <video
            src={siteSrc(clip)}
            use:swipes={touch}
            controls
            autoplay
            playsinline
            class:gone={!showFull}
            onloadeddata={whileShown(() => (fullState = 'ready'))}
            onerror={whileShown(() => (fullState = 'failed'))}
          ></video>
        {:else}
          {#if full && fullState === 'loading'}
            <!-- The full image loads out of sight, then replaces the preview. -->
            <img
              class="gone"
              src={siteSrc(full)}
              alt=""
              onload={whileShown(() => (fullState = 'ready'))}
              onerror={whileShown(() => (fullState = 'failed'))}
            />
          {/if}
          {#if showFull && full}
            <ZoomImage
              src={siteSrc(full)}
              alt={file.name}
              onerror={() => (fullState = 'failed')}
              fill={view.full}
              {...touch}
            />
          {:else if thumb && thumbState !== 'failed'}
            <ZoomImage
              src={siteSrc(thumb)}
              alt={file.name}
              onload={() => (thumbState = 'ready')}
              onerror={() => (thumbState = 'failed')}
              fill={view.full}
              {...touch}
            />
          {/if}
        {/if}
      {/key}
      {#if waiting}<span class="state"><Spinner /></span>{/if}
      {#if failed}
        <span class="state faint">{clip ? t('lightbox.videoFailed') : t('lightbox.failed')}</span>
      {/if}
      {#if upgrading}
        <span class="note" transition:fade={{ duration: 140 }}>
          <Spinner size={12} />
          {t('lightbox.loadingFull')}
        </span>
      {:else if thumbOnly}
        <span class="note" transition:fade={{ duration: 140 }}>{t('lightbox.thumbOnly')}</span>
      {/if}
      {#if files.length > 1}
        <button class="nav next" aria-label={t('lightbox.next')} onclick={() => step(1)}>
          <Icon name="chevronRight" size={26} />
        </button>
      {/if}
    </div>
    <div class="under">
      {#if files.length > 1}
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
      <footer class="faint">{t('lightbox.keys')}</footer>
    </div>
  </div>
{/if}

<style>
  .lightbox {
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
    gap: 10px;
    padding: 10px 14px;
  }
  .name {
    flex: 1;
    min-width: 0;
    font-weight: 600;
  }
  /* A small window: the name over the buttons, not squeezed out by them. */
  @media (max-width: 640px) {
    header {
      flex-wrap: wrap;
    }
    .name {
      flex: 1 0 100%;
    }
    .count {
      margin-right: auto;
    }
  }
  .count {
    font-size: var(--fs-sm);
    opacity: 0.75;
  }
  .pick {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 12px;
    border-radius: 99px;
    border: 1px solid rgb(255 255 255 / 0.25);
    background: rgb(255 255 255 / 0.08);
    color: #fff;
    font-size: var(--fs-sm);
  }
  .pick.on {
    background: var(--act, var(--accent));
    border-color: var(--act, var(--accent));
    color: var(--act-text, var(--accent-contrast));
  }
  .stage {
    display: grid;
    /* One cell as big as the space left, so big images and videos fit
       inside it instead of being cut off. */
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
  /* Loads out of sight until it can replace the preview. */
  .gone {
    position: absolute;
    width: 1px;
    height: 1px;
    opacity: 0;
    pointer-events: none;
  }
  .state {
    position: absolute;
  }
  .note {
    position: absolute;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    /* Above the picture, clear of the zoom bar at the bottom. */
    top: 10px;
    padding: 4px 12px;
    border-radius: 99px;
    background: rgb(0 0 0 / 0.6);
    font-size: var(--fs-sm);
    opacity: 0.85;
  }
  .nav {
    position: absolute;
    top: 50%;
    translate: 0 -50%;
    width: 44px;
    height: 44px;
    border-radius: 99px;
    border: 0;
    display: grid;
    place-items: center;
    background: rgb(255 255 255 / 0.1);
    color: #fff;
    transition: background-color var(--dur-fast) var(--ease);
  }
  .nav:hover {
    background: rgb(255 255 255 / 0.2);
  }
  .prev {
    left: 12px;
  }
  .next {
    right: 12px;
  }
  footer {
    padding: 8px 14px 12px;
    text-align: center;
    font-size: var(--fs-xs);
    color: rgb(255 255 255 / 0.6);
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
