<script lang="ts" generics="T extends string | number">
  /**
   * A choice from a list. The control is the system's own, so the keyboard
   * and screen readers work as everywhere; on a computer its list is drawn by
   * the app. A phone keeps its own picker, which is made for fingers.
   */
  import { tick } from 'svelte';
  import { scale } from 'svelte/transition';
  import { portal } from '../actions/portal';
  import { spring } from '../motion';
  import { isAndroid } from '../state/app.svelte';
  import Icon from './Icon.svelte';

  interface Props {
    value: T;
    options: Array<{ value: T; label: string }>;
    label: string;
    onchange?: (value: T) => void;
  }

  let { value = $bindable(), options, label, onchange }: Props = $props();
  const uid = $props.id();
  const MARGIN = 8;
  const ROW = 34;

  let control = $state<HTMLSelectElement>();
  let list = $state<HTMLElement>();
  let open = $state(false);
  let active = $state(0);
  let box = $state({ left: 0, top: 0, width: 0, height: 0, up: false });
  let typed = '';
  let typedAt = 0;

  function choose(next: T) {
    if (next === value) return;
    value = next;
    onchange?.(next);
  }

  async function show() {
    const r = control!.getBoundingClientRect();
    const frame = parseFloat(getComputedStyle(control!).getPropertyValue('--frame-h'));
    const wanted = options.length * ROW + 10;
    const below = innerHeight - r.bottom - 4 - MARGIN;
    const above = r.top - 4 - MARGIN - frame;
    const up = below < wanted && above > below;
    const height = Math.min(wanted, up ? above : below);
    box = {
      left: Math.max(MARGIN, Math.min(r.left, innerWidth - r.width - MARGIN)),
      top: up ? r.top - 4 - height : r.bottom + 4,
      width: r.width,
      height,
      up,
    };
    active = Math.max(
      0,
      options.findIndex((o) => o.value === value),
    );
    open = true;
    await tick();
    list?.focus({ preventScroll: true });
    reveal();
  }

  function close(focus = true) {
    if (!open) return;
    open = false;
    if (focus) control?.focus({ preventScroll: true });
  }

  const reveal = () => list?.children[active]?.scrollIntoView({ block: 'nearest' });

  function pick(index: number) {
    close();
    choose(options[index]!.value);
  }

  /** Letters go to the next choice that starts with them. */
  function type(key: string) {
    const now = performance.now();
    typed = now - typedAt > 700 ? key : typed + key;
    typedAt = now;
    const from = typed.length === 1 ? active + 1 : active;
    for (let i = 0; i < options.length; i += 1) {
      const at = (from + i) % options.length;
      if (options[at]!.label.toLowerCase().startsWith(typed.toLowerCase())) {
        active = at;
        return;
      }
    }
  }

  function onlist(event: KeyboardEvent) {
    const end = options.length - 1;
    const to: Record<string, number> = {
      ArrowDown: Math.min(end, active + 1),
      ArrowUp: Math.max(0, active - 1),
      Home: 0,
      End: end,
    };
    const next = to[event.key];
    if (next !== undefined) active = next;
    else if (event.key === 'Enter' || event.key === ' ') pick(active);
    else if (event.key === 'Escape') close();
    else if (event.key === 'Tab') return close();
    else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey) type(event.key);
    else return;
    event.preventDefault();
    event.stopPropagation();
    reveal();
  }

  function oncontrol(event: KeyboardEvent) {
    const opens =
      [' ', 'Enter', 'F4'].includes(event.key) || (event.altKey && /^Arrow/.test(event.key));
    if (isAndroid() || !opens) return;
    event.preventDefault();
    void show();
  }
</script>

<svelte:window onresize={() => close(false)} onblur={() => close(false)} />

<span class="select">
  <select
    bind:this={control}
    aria-label={label}
    value={String(value)}
    onmousedown={(e) => {
      if (isAndroid() || e.button !== 0) return;
      e.preventDefault();
      void show();
    }}
    onkeydown={oncontrol}
    onchange={(e) => {
      const raw = e.currentTarget.value;
      choose(options.find((o) => String(o.value) === raw)!.value);
      // The owner may keep its value: the control goes back to it.
      control!.value = String(value);
    }}
  >
    {#each options as option (option.value)}
      <option value={`${option.value}`}>{option.label}</option>
    {/each}
  </select>
  <span class="chevron" class:open><Icon name="chevronDown" /></span>
</span>

{#if open}
  <div class="layer" use:portal={document.getElementById('app')}>
    <!-- A click beside the list closes it and does nothing else. -->
    <button class="beside" tabindex="-1" aria-hidden="true" onmousedown={() => close()}></button>
    <div
      class="list"
      class:up={box.up}
      role="listbox"
      tabindex="-1"
      aria-label={label}
      aria-activedescendant="{uid}-{active}"
      bind:this={list}
      onkeydown={onlist}
      onfocusout={() => close(false)}
      style:left="{box.left}px"
      style:top="{box.top}px"
      style:min-width="{box.width}px"
      style:height="{box.height}px"
      in:scale={{ start: 0.94, duration: 260, easing: spring }}
      out:scale={{ start: 0.97, duration: 90 }}
    >
      {#each options as option, i (option.value)}
        <!-- svelte-ignore a11y_click_events_have_key_events (the list has the keys) -->
        <div
          class="option"
          class:active={i === active}
          id="{uid}-{i}"
          role="option"
          tabindex="-1"
          aria-selected={option.value === value}
          onpointermove={() => (active = i)}
          onmousedown={(e) => e.preventDefault()}
          onclick={() => pick(i)}
        >
          <span class="truncate">{option.label}</span>
          {#if option.value === value}<Icon name="check" />{/if}
        </div>
      {/each}
    </div>
  </div>
{/if}

<style>
  .select {
    position: relative;
    display: inline-flex;
    min-width: 0;
  }
  select {
    appearance: none;
    height: 34px;
    min-width: 180px;
    max-width: 100%;
    padding: 0 34px 0 12px;
    border-radius: var(--radius-md);
    border: 1px solid var(--border);
    background: var(--bg-elev-2);
    color: var(--text);
    font-size: var(--fs-md);
    cursor: default;
    transition:
      border-color var(--dur-fast) var(--ease),
      box-shadow var(--dur-fast) var(--ease);
  }
  select:hover {
    border-color: var(--border-strong);
  }
  select:focus-visible {
    outline: none;
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-softer);
  }
  option {
    background: var(--bg-elev);
    color: var(--text);
  }
  .chevron {
    position: absolute;
    right: 9px;
    top: 50%;
    translate: 0 -50%;
    display: flex;
    pointer-events: none;
    color: var(--text-faint);
    transition: transform var(--dur) var(--spring);
  }
  .chevron.open {
    transform: rotate(180deg);
  }
  .layer {
    position: fixed;
    inset: 0;
    /* Above the dialogs: a list can be opened in one. */
    z-index: 1100;
  }
  .beside {
    position: absolute;
    inset: 0;
    border: 0;
    background: none;
    cursor: default;
  }
  .list {
    position: absolute;
    padding: 5px;
    overflow-y: auto;
    border-radius: 11px 8px 12px 8px;
    background: var(--bg-elev-3);
    box-shadow: var(--shadow-lg);
    transform-origin: 50% 0;
    outline: none;
  }
  .list.up {
    transform-origin: 50% 100%;
  }
  .option {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 14px;
    height: 34px;
    padding: 0 10px;
    border-radius: 6px;
    cursor: default;
  }
  .option.active {
    background: var(--stroke);
  }
  .option :global(.icon) {
    color: var(--second);
  }
</style>
