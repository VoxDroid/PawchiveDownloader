<script lang="ts">
  /**
   * A color of one's own, picked from a small palette or typed. A phone keeps
   * its own color picker.
   */
  import { tick } from 'svelte';
  import { scale } from 'svelte/transition';
  import { PALETTE, readColor } from '../../lib/color';
  import { placeTip } from '../../lib/tips';
  import { portal } from '../actions/portal';
  import { spring } from '../motion';
  import { isAndroid } from '../state/app.svelte';
  import Icon from './Icon.svelte';
  import TextInput from './TextInput.svelte';

  interface Props {
    value: string;
    label: string;
    onchange: (value: string) => void;
  }

  let { value, label, onchange }: Props = $props();
  const WIDTH = 316;
  const HEIGHT = 208;
  const COLUMNS = PALETTE[0]!.length;
  const colors = PALETTE.flat();

  let control = $state<HTMLButtonElement>();
  let panel = $state<HTMLElement>();
  let open = $state(false);
  let active = $state(0);
  let typed = $state('');
  let wrong = $state(false);
  let box = $state({ x: 0, y: 0, up: false });

  const focusActive = async () => {
    await tick();
    panel?.querySelector<HTMLElement>('.on')?.focus({ preventScroll: true });
  };

  async function show() {
    const r = control!.getBoundingClientRect();
    const top = parseFloat(getComputedStyle(control!).getPropertyValue('--frame-h'));
    const { x, y, side } = placeTip(
      r,
      { width: WIDTH, height: HEIGHT },
      { width: innerWidth, height: innerHeight, top },
      'bottom',
    );
    box = { x, y, up: side === 'top' };
    active = Math.max(0, colors.indexOf(value));
    typed = value;
    wrong = false;
    open = true;
    await focusActive();
  }

  function close(focus = true) {
    if (!open) return;
    open = false;
    if (focus) control?.focus({ preventScroll: true });
  }

  function pick(color: string) {
    onchange(color);
    close();
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      close();
      return;
    }
    if (!(event.target as HTMLElement).classList.contains('on')) return;
    const by: Record<string, number> = {
      ArrowLeft: -1,
      ArrowRight: 1,
      ArrowUp: -COLUMNS,
      ArrowDown: COLUMNS,
    };
    const step = by[event.key];
    if (step === undefined) return;
    event.preventDefault();
    event.stopPropagation();
    if (colors[active + step]) active += step;
    void focusActive();
  }
</script>

<svelte:window onresize={() => close(false)} onblur={() => close(false)} />

{#if isAndroid()}
  <label class="own" style:--c={value} data-tip={label}>
    <input
      type="color"
      aria-label={label}
      {value}
      onchange={(e) => onchange(e.currentTarget.value)}
    />
    <Icon name="plus" />
  </label>
{:else}
  <button
    type="button"
    class="own"
    style:--c={value}
    aria-label={label}
    aria-haspopup="dialog"
    aria-expanded={open}
    data-tip={label}
    bind:this={control}
    onclick={show}
  >
    <Icon name="plus" />
  </button>
{/if}

{#if open}
  <div class="layer" use:portal={document.getElementById('app')}>
    <!-- A click beside the palette closes it and does nothing else. -->
    <button class="beside" tabindex="-1" aria-hidden="true" onmousedown={() => close()}></button>
    <div
      class="palette"
      class:up={box.up}
      role="dialog"
      tabindex="-1"
      aria-label={label}
      bind:this={panel}
      {onkeydown}
      onfocusout={(e) => {
        // Tab went past the last one.
        if (e.relatedTarget && !panel?.contains(e.relatedTarget as Node)) close(false);
      }}
      style:left="{box.x}px"
      style:top="{box.y}px"
      style:width="{WIDTH}px"
      in:scale={{ start: 0.94, duration: 260, easing: spring }}
      out:scale={{ start: 0.97, duration: 90 }}
    >
      <div class="colors" role="group" aria-label={label}>
        {#each colors as color, i (color)}
          <button
            type="button"
            class:on={i === active}
            class:picked={color === value}
            style:background={color}
            tabindex={i === active ? 0 : -1}
            aria-label={color}
            aria-pressed={color === value}
            onclick={() => pick(color)}
          ></button>
        {/each}
      </div>
      <form
        onsubmit={(e) => {
          e.preventDefault();
          const color = readColor(typed);
          wrong = !color;
          if (color) pick(color);
        }}
      >
        <span class="sample" style:background={readColor(typed) ?? 'transparent'}></span>
        <TextInput label="#rrggbb" placeholder="#rrggbb" mono invalid={wrong} bind:value={typed} />
      </form>
    </div>
  </div>
{/if}

<style>
  button {
    padding: 0;
    border: 0;
    background: none;
  }
  .own {
    position: relative;
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    color: var(--text);
  }
  .own input {
    position: absolute;
    inset: 0;
    opacity: 0;
  }
  .layer {
    position: fixed;
    inset: 0;
    z-index: 1100;
  }
  .beside {
    position: absolute;
    inset: 0;
  }
  .palette {
    position: absolute;
    padding: 12px;
    border-radius: var(--radius-lg);
    background: var(--bg-elev-3);
    box-shadow: var(--shadow-lg);
    transform-origin: 50% 0;
    outline: none;
  }
  .palette.up {
    transform-origin: 50% 100%;
  }
  .colors {
    display: grid;
    grid-template-columns: repeat(12, 1fr);
    gap: 3px;
    margin-bottom: 12px;
  }
  .colors button {
    height: 24px;
    transition: transform var(--dur-fast) var(--ease);
  }
  .colors button:hover {
    transform: scale(1.18);
  }
  .colors button.picked,
  .colors button:focus-visible {
    outline: 2px solid var(--text);
    outline-offset: 1px;
    z-index: 1;
  }
  form {
    display: grid;
    grid-template-columns: 34px 1fr;
    gap: 8px;
  }
  .sample {
    border: 1px solid var(--border-strong);
  }
</style>
