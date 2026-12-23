<script lang="ts">
  /**
   * A video tile: its first frame once it comes near the screen (so a big
   * library does not open every video at once), playing muted while the
   * pointer is on it.
   */
  import { onMount } from 'svelte';
  import { isAndroid } from '../../ui/state/app.svelte';
  import Icon from '../../ui/components/Icon.svelte';

  let { src, still }: { src: string; still: string } = $props();

  // A phone has few video players to go round: it gets a picture of each.
  const phone = isAndroid();
  let failed = $state(false);

  let box: HTMLElement;
  let video = $state<HTMLVideoElement>();
  let near = $state(false);
  let ready = $state(false);

  onMount(() => {
    const io = new IntersectionObserver(
      (entries) => {
        const visible = entries.some((e) => e.isIntersecting);
        if (visible) {
          near = true;
        } else {
          video?.pause();
          near = false;
          ready = false;
        }
      },
      { rootMargin: '400px' },
    );
    io.observe(box);
    return () => io.disconnect();
  });
</script>

<span class="frame" bind:this={box}>
  <span class="placeholder"><Icon name="video" size={28} /></span>
  {#if phone && !failed}
    <img src={still} alt="" loading="lazy" decoding="async" onerror={() => (failed = true)} />
  {:else if near}
    <video
      bind:this={video}
      class:ready
      src={`${src}#t=0.1`}
      muted
      loop
      playsinline
      preload="metadata"
      onloadeddata={() => (ready = true)}
      onpointerenter={() => void video?.play().catch(() => undefined)}
      onpointerleave={() => video?.pause()}
    ></video>
  {/if}
</span>

<style>
  .frame,
  .placeholder,
  img,
  video {
    position: absolute;
    inset: 0;
  }
  .placeholder {
    display: grid;
    place-items: center;
    color: var(--text-faint);
  }
  img,
  video {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  video {
    opacity: 0;
    transition: opacity var(--dur) var(--ease);
  }
  video.ready {
    opacity: 1;
  }
</style>
