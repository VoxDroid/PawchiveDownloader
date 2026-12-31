<script lang="ts">
  /**
   * A time of day: hours and minutes of 24, typed or turned with the arrow
   * keys. A phone keeps its own clock, which is made for fingers.
   */
  import { isAndroid, t } from '../state/app.svelte';
  import TextInput from './TextInput.svelte';

  interface Props {
    /** `HH:MM`. */
    value: string;
    label: string;
    onchange: (value: string) => void;
  }

  let { value, label, onchange }: Props = $props();

  const PARTS = [
    { name: 'time.hours', max: 23, page: 6 },
    { name: 'time.minutes', max: 59, page: 10 },
  ] as const;
  const parts = $derived(value.split(':').map(Number));
  const two = (n: number) => String(n).padStart(2, '0');
  let fields: HTMLInputElement[] = [];
  /** The digit typed first, while a second one may follow. */
  let typed = '';

  function put(i: number, n: number) {
    const next = parts.map((part, at) => two(at === i ? n : part)).join(':');
    fields[i]!.value = two(n);
    if (next !== value) onchange(next);
  }

  function onkeydown(i: number, event: KeyboardEvent) {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const { max, page } = PARTS[i]!;
    const now = parts[i]!;
    const turn = (by: number) => (((now + by) % (max + 1)) + max + 1) % (max + 1);
    const to = {
      ArrowUp: turn(1),
      ArrowDown: turn(-1),
      PageUp: turn(page),
      PageDown: turn(-page),
      Home: 0,
      End: max,
    }[event.key];
    if (to !== undefined) {
      event.preventDefault();
      typed = '';
      put(i, to);
      fields[i]!.select();
    } else if (/^\d$/.test(event.key)) {
      event.preventDefault();
      type(i, event.key);
    } else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      event.preventDefault();
      fields[event.key === 'ArrowLeft' ? 0 : 1]!.focus();
    }
  }

  /** One digit: with the one before it where that is a time, else by itself. */
  function type(i: number, digit: string) {
    const { max } = PARTS[i]!;
    const both = Number(typed + digit);
    const n = typed && both <= max ? both : Number(digit);
    // No second digit can follow one this high, or a second one.
    const full = (typed !== '' && both <= max) || n * 10 > max;
    typed = full ? '' : digit;
    put(i, n);
    if (full && i === 0) fields[1]!.focus();
    else fields[i]!.select();
  }

  /** What a phone's keyboard or a paste put in, where no key press said it. */
  function oninput(i: number) {
    const digits = fields[i]!.value.replace(/\D/g, '').slice(-2);
    const n = Number(digits);
    put(i, digits && n <= PARTS[i]!.max ? n : parts[i]!);
  }
</script>

{#if isAndroid()}
  <TextInput {label} type="time" {value} onchange={(v) => v && onchange(v)} />
{:else}
  <span class="field" role="group" aria-label={label}>
    {#each PARTS as part, i (part.name)}
      {#if i}<span class="colon" aria-hidden="true">:</span>{/if}
      <input
        bind:this={fields[i]}
        type="text"
        inputmode="numeric"
        role="spinbutton"
        aria-label={t(part.name, { label })}
        aria-valuemin="0"
        aria-valuemax={part.max}
        aria-valuenow={parts[i]}
        aria-valuetext={two(parts[i]!)}
        autocomplete="off"
        value={two(parts[i]!)}
        onfocus={(e) => {
          typed = '';
          e.currentTarget.select();
        }}
        onkeydown={(e) => onkeydown(i, e)}
        oninput={() => oninput(i)}
      />
    {/each}
  </span>
{/if}

<style>
  .field {
    display: inline-flex;
    align-items: center;
    height: 34px;
    border-radius: var(--radius-md);
    background: var(--bg-elev-2);
    border: 1px solid var(--border);
  }
  .field:focus-within {
    border-color: var(--accent);
  }
  input {
    width: 3.2ch;
    height: 100%;
    padding: 0;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--text);
    font-size: var(--fs-lg);
    font-variant-numeric: tabular-nums;
    text-align: center;
    caret-color: transparent;
  }
  input:focus {
    background: var(--text);
    color: var(--bg);
  }
  input:focus-visible {
    box-shadow: none;
  }
  .colon {
    padding: 0 2px;
    font-weight: 700;
  }
</style>
