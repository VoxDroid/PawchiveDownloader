<script lang="ts">
  /**
   * A day, picked from a small calendar. A phone keeps its own date picker,
   * which is made for fingers.
   */
  import { tick } from 'svelte';
  import { scale } from 'svelte/transition';
  import {
    addDays,
    addMonths,
    firstWeekday,
    monthDays,
    today,
    within,
    writeDay,
  } from '../../lib/calendar';
  import { placeTip } from '../../lib/tips';
  import { portal } from '../actions/portal';
  import { spring } from '../motion';
  import { app, isAndroid, t } from '../state/app.svelte';
  import Icon from './Icon.svelte';
  import TextInput from './TextInput.svelte';

  interface Props {
    /** `YYYY-MM-DD`, or empty for no day. */
    value: string;
    label: string;
    /** The first and the last day that can be picked. */
    min?: string;
    max?: string;
  }

  let { value = $bindable(), label, min = '', max = '' }: Props = $props();
  const uid = $props.id();
  const WIDTH = 272;
  const HEIGHT = 326;

  let control = $state<HTMLButtonElement>();
  let panel = $state<HTMLElement>();
  let open = $state(false);
  /** The months of a year instead of the days of a month. */
  let months = $state(false);
  let active = $state('');
  let box = $state({ x: 0, y: 0, up: false });

  let now = $state('');
  const weekStart = $derived(firstWeekday(app.locale));
  const days = $derived(monthDays(active, weekStart));
  const allowed = (day: string) => within(day, min, max) === day;
  const write = (day: string, options?: Intl.DateTimeFormatOptions) =>
    writeDay(day, app.locale, options);
  const monthName = (day: string) => write(day, { month: 'long', year: 'numeric' });
  /** "Today" as the language says it. */
  const todayWord = $derived.by(() => {
    const word = new Intl.RelativeTimeFormat(app.locale, { numeric: 'auto' }).format(0, 'day');
    return word.charAt(0).toLocaleUpperCase(app.locale) + word.slice(1);
  });
  /** What the arrows beside the month, or the year, go to. */
  const step = $derived(months ? 12 : 1);
  const stepName = (n: number) =>
    write(
      addMonths(active, n * step),
      months ? { year: 'numeric' } : { month: 'long', year: 'numeric' },
    );

  const focusActive = async () => {
    await tick();
    panel?.querySelector<HTMLElement>('.on')?.focus({ preventScroll: true });
  };

  async function show() {
    const r = control!.getBoundingClientRect();
    const top = parseFloat(getComputedStyle(control!).getPropertyValue('--frame-h'));
    const { x, y, side } = placeTip(
      { left: r.left, top: r.top, width: WIDTH, height: r.height },
      { width: WIDTH, height: HEIGHT },
      { width: innerWidth, height: innerHeight, top },
      'bottom',
    );
    box = { x, y, up: side === 'top' };
    now = today();
    active = value || within(now, min, max);
    months = false;
    open = true;
    await focusActive();
  }

  function close(focus = true) {
    if (!open) return;
    open = false;
    if (focus) control?.focus({ preventScroll: true });
  }

  function pick(day: string) {
    if (!allowed(day)) return;
    value = day;
    close();
  }

  function pickMonth(day: string) {
    active = day;
    months = false;
    void focusActive();
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      if (months) pickMonth(active);
      else close();
      return;
    }
    // The other buttons keep their own keys.
    if (!(event.target as HTMLElement).classList.contains('on')) return;
    const weekday = days.indexOf(active) % 7;
    const to: Record<string, () => string> = months
      ? {
          ArrowLeft: () => addMonths(active, -1),
          ArrowRight: () => addMonths(active, 1),
          ArrowUp: () => addMonths(active, -3),
          ArrowDown: () => addMonths(active, 3),
          PageUp: () => addMonths(active, -12),
          PageDown: () => addMonths(active, 12),
        }
      : {
          ArrowLeft: () => addDays(active, -1),
          ArrowRight: () => addDays(active, 1),
          ArrowUp: () => addDays(active, -7),
          ArrowDown: () => addDays(active, 7),
          Home: () => addDays(active, -weekday),
          End: () => addDays(active, 6 - weekday),
          PageUp: () => addMonths(active, event.shiftKey ? -12 : -1),
          PageDown: () => addMonths(active, event.shiftKey ? 12 : 1),
        };
    const move = to[event.key];
    if (!move) return;
    event.preventDefault();
    event.stopPropagation();
    active = move();
    void focusActive();
  }
</script>

<svelte:window onresize={() => close(false)} onblur={() => close(false)} />

{#if isAndroid()}
  <TextInput {label} type="date" {min} {max} bind:value />
{:else}
  <span class="field" class:open>
    <button
      type="button"
      class="day"
      class:empty={!value}
      aria-label={value ? `${label}: ${write(value)}` : label}
      aria-haspopup="dialog"
      aria-expanded={open}
      bind:this={control}
      onclick={show}
    >
      <Icon name="calendar" />
      <span class="truncate">{value ? write(value) : label}</span>
    </button>
    {#if value}
      <button
        type="button"
        class="clear"
        aria-label={`${t('common.clear')}: ${label}`}
        onclick={() => {
          value = '';
          control?.focus();
        }}
      >
        <Icon name="close" />
      </button>
    {/if}
  </span>
{/if}

{#if open}
  <div class="layer" use:portal={document.getElementById('app')}>
    <!-- A click beside the calendar closes it and does nothing else. -->
    <button class="beside" tabindex="-1" aria-hidden="true" onmousedown={() => close()}></button>
    <div
      class="calendar"
      class:up={box.up}
      role="dialog"
      tabindex="-1"
      aria-label={label}
      bind:this={panel}
      {onkeydown}
      onfocusout={(e) => {
        // Tab went past the last button.
        if (e.relatedTarget && !panel?.contains(e.relatedTarget as Node)) close(false);
      }}
      style:left="{box.x}px"
      style:top="{box.y}px"
      style:width="{WIDTH}px"
      in:scale={{ start: 0.94, duration: 260, easing: spring }}
      out:scale={{ start: 0.97, duration: 90 }}
    >
      <div class="head">
        <button
          type="button"
          class="turn"
          aria-label={stepName(-1)}
          onclick={() => (active = addMonths(active, -step))}
        >
          <Icon name="chevronLeft" />
        </button>
        <button
          type="button"
          class="title"
          aria-expanded={months}
          onclick={() => {
            months = !months;
            void focusActive();
          }}
        >
          <span id="{uid}-title" aria-live="polite">
            {months ? write(active, { year: 'numeric' }) : monthName(active)}
          </span>
          <span class="chevron" class:turned={months}><Icon name="chevronDown" /></span>
        </button>
        <button
          type="button"
          class="turn"
          aria-label={stepName(1)}
          onclick={() => (active = addMonths(active, step))}
        >
          <Icon name="chevronRight" />
        </button>
      </div>

      {#if months}
        <div class="months" role="group" aria-labelledby="{uid}-title">
          {#each Array.from({ length: 12 }, (_, i) => i) as i (i)}
            {@const day = addMonths(active, i + 1 - Number(active.slice(5, 7)))}
            <button
              type="button"
              class:on={day === active}
              class:now={day.slice(0, 7) === now.slice(0, 7)}
              tabindex={day === active ? 0 : -1}
              aria-label={monthName(day)}
              onclick={() => pickMonth(day)}
            >
              {write(day, { month: 'short' })}
            </button>
          {/each}
        </div>
      {:else}
        <div class="week" aria-hidden="true">
          {#each days.slice(0, 7) as day (day)}
            <span>{write(day, { weekday: 'narrow' })}</span>
          {/each}
        </div>
        <div class="days" role="group" aria-labelledby="{uid}-title">
          {#each days as day (day)}
            <button
              type="button"
              class:on={day === active}
              class:picked={day === value}
              class:now={day === now}
              class:other={day.slice(0, 7) !== active.slice(0, 7)}
              tabindex={day === active ? 0 : -1}
              aria-label={write(day, { dateStyle: 'full' })}
              aria-pressed={day === value}
              aria-disabled={!allowed(day)}
              onclick={() => pick(day)}
            >
              {Number(day.slice(8))}
            </button>
          {/each}
        </div>
      {/if}

      <div class="foot">
        <button type="button" aria-disabled={!allowed(now)} onclick={() => pick(now)}>
          {todayWord}
        </button>
        {#if value}
          <button
            type="button"
            onclick={() => {
              value = '';
              close();
            }}
          >
            {t('common.clear')}
          </button>
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .field {
    display: inline-flex;
    align-items: center;
    height: 34px;
    min-width: 132px;
    border-radius: var(--radius-md);
    background: var(--bg-elev-2);
    border: 1px solid var(--border);
    transition:
      border-color var(--dur-fast) var(--ease),
      box-shadow var(--dur-fast) var(--ease);
  }
  .field:hover {
    border-color: var(--border-strong);
  }
  .field:focus-within,
  .field.open {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-softer);
  }
  button {
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    cursor: default;
  }
  .day {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 8px;
    min-width: 0;
    height: 100%;
    padding: 0 11px;
    text-align: left;
    white-space: nowrap;
    outline: none;
  }
  .day :global(.icon) {
    color: var(--text-faint);
  }
  .day.empty {
    color: var(--text-muted);
  }
  .clear {
    display: inline-flex;
    margin-right: 4px;
    padding: 4px;
    border-radius: var(--radius-sm);
    color: var(--text-faint);
  }
  .clear:hover {
    color: var(--text);
    background: var(--bg-hover);
  }
  .layer {
    position: fixed;
    inset: 0;
    z-index: 1100;
  }
  .beside {
    position: absolute;
    inset: 0;
    cursor: default;
  }
  .calendar {
    position: absolute;
    padding: 10px;
    border-radius: 13px 9px 14px 10px;
    background: var(--bg-elev-3);
    box-shadow: var(--shadow-lg);
    transform-origin: 40px 0;
    outline: none;
  }
  .calendar.up {
    transform-origin: 40px 100%;
  }
  .calendar button {
    border-radius: 7px;
    transition: background-color var(--dur-fast) var(--ease);
  }
  .calendar button:hover {
    background: var(--bg-hover);
  }
  .calendar button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 4px;
    margin-bottom: 6px;
  }
  .turn {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    padding: 0;
  }
  .title {
    display: flex;
    flex: 1;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 32px;
    font-weight: 650;
  }
  .title span:first-child::first-letter {
    text-transform: uppercase;
  }
  .chevron {
    display: flex;
    color: var(--text-faint);
    transition: transform var(--dur) var(--spring);
  }
  .chevron.turned {
    transform: rotate(180deg);
  }
  .week,
  .days {
    display: grid;
    grid-template-columns: repeat(7, 1fr);
  }
  .week span {
    padding: 4px 0;
    text-align: center;
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
  .days button {
    height: 33px;
    padding: 0;
    font-variant-numeric: tabular-nums;
  }
  .months {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 4px;
    height: 222px;
  }
  .months button {
    padding: 0 4px;
  }
  .other {
    color: var(--text-faint);
  }
  .now {
    color: var(--second);
    font-weight: 700;
  }
  .calendar button.picked {
    background: var(--stroke);
    color: var(--text);
    font-weight: 700;
  }
  .calendar button[aria-disabled='true'] {
    opacity: 0.35;
    background: none;
    cursor: default;
  }
  .foot {
    display: flex;
    justify-content: space-between;
    margin-top: 6px;
    padding-top: 6px;
    border-top: 1px solid var(--border);
  }
  .foot button {
    height: 30px;
    padding: 0 10px;
    color: var(--text-muted);
  }
</style>
