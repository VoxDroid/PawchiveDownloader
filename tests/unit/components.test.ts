import { fireEvent, render, screen } from '@testing-library/svelte';
import { createRawSnippet } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import { setBackend } from '../../src/lib/api';
import Checkbox from '../../src/ui/components/Checkbox.svelte';
import Chip from '../../src/ui/components/Chip.svelte';
import JobCard from '../../src/ui/components/JobCard.svelte';
import Progress from '../../src/ui/components/Progress.svelte';
import Segmented from '../../src/ui/components/Segmented.svelte';
import Switch from '../../src/ui/components/Switch.svelte';
import VirtualList from '../../src/ui/components/VirtualList.svelte';
import type { JobSummary } from '../../src/lib/types';

function job(overrides: Partial<JobSummary> = {}): JobSummary {
  return {
    id: 'job-1',
    title: 'Early access',
    subtitle: 'Histy',
    creator: { service: 'patreon', id: '1', name: 'Histy' },
    status: 'running',
    mode: 'zip',
    createdAt: 0,
    startedAt: 0,
    finishedAt: null,
    postCount: 1,
    scan: null,
    error: null,
    folder: '/downloads',
    stats: {
      total: 4,
      done: 1,
      failed: 1,
      skipped: 1,
      cancelled: 0,
      active: 1,
      bytes: 2_097_152,
      totalBytes: 4_194_304,
      partial: 0.5,
    },
    speed: 1_048_576,
    current: ['a.png'],
    ...overrides,
  };
}

describe('Checkbox', () => {
  it('toggles by click and keyboard', async () => {
    const onchange = vi.fn();
    render(Checkbox, { label: 'Pick me', onchange });
    const box = screen.getByRole('checkbox', { name: 'Pick me' });
    expect(box).toHaveAttribute('aria-checked', 'false');
    await fireEvent.click(box);
    expect(box).toHaveAttribute('aria-checked', 'true');
    await fireEvent.keyDown(box, { key: ' ' });
    expect(box).toHaveAttribute('aria-checked', 'false');
    expect(onchange.mock.calls.map((c) => c[0])).toEqual([true, false]);
  });

  it('shows the mixed state and respects disabled', async () => {
    const onchange = vi.fn();
    render(Checkbox, { label: 'Mixed', indeterminate: true, disabled: true, onchange });
    const box = screen.getByRole('checkbox', { name: 'Mixed' });
    expect(box).toHaveAttribute('aria-checked', 'mixed');
    await fireEvent.click(box);
    expect(onchange).not.toHaveBeenCalled();
  });
});

describe('Switch', () => {
  it('flips its state', async () => {
    const onchange = vi.fn();
    render(Switch, { label: 'Notifications', onchange });
    const toggle = screen.getByRole('switch', { name: 'Notifications' });
    await fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    expect(onchange).toHaveBeenCalledWith(true);
  });
});

describe('Segmented', () => {
  it('selects options by click and arrow keys', async () => {
    const onchange = vi.fn();
    render(Segmented, {
      label: 'Mode',
      value: 'a',
      onchange,
      options: [
        { value: 'a', label: 'Alpha' },
        { value: 'b', label: 'Beta' },
        { value: 'c', label: 'Gamma' },
      ],
    });
    await fireEvent.click(screen.getByRole('radio', { name: 'Beta' }));
    expect(screen.getByRole('radio', { name: 'Beta' })).toHaveAttribute('aria-checked', 'true');
    const group = screen.getByRole('radiogroup', { name: 'Mode' });
    await fireEvent.keyDown(group, { key: 'ArrowRight' });
    await fireEvent.keyDown(group, { key: 'ArrowRight' });
    await fireEvent.keyDown(group, { key: 'ArrowLeft' });
    await fireEvent.keyDown(group, { key: 'Enter' });
    expect(onchange.mock.calls.map((c) => c[0])).toEqual(['b', 'c', 'a', 'c']);
  });
});

describe('Chip and Progress', () => {
  it('renders a pressed chip with a count', async () => {
    const onclick = vi.fn();
    render(Chip, { label: 'Images', count: 5, active: true, onclick });
    const chip = screen.getByRole('button', { name: /Images/ });
    expect(chip).toHaveAttribute('aria-pressed', 'true');
    expect(chip).toHaveTextContent('5');
    await fireEvent.click(chip);
    expect(onclick).toHaveBeenCalledOnce();
  });

  it('clamps progress values', () => {
    render(Progress, { value: 1.7, label: 'Loading' });
    expect(screen.getByRole('progressbar', { name: 'Loading' })).toHaveAttribute(
      'aria-valuenow',
      '100',
    );
  });
});

describe('JobCard', () => {
  it('summarises a running job', () => {
    render(JobCard, { job: job() });
    expect(screen.getByText('Early access')).toBeInTheDocument();
    expect(screen.getByText('1 of 4 done')).toBeInTheDocument();
    expect(screen.getByText('1 failed')).toBeInTheDocument();
    expect(screen.getByText('1 skipped')).toBeInTheDocument();
    expect(screen.getByText('2.00 MB')).toBeInTheDocument();
    expect(screen.getByText('1.00 MB/s')).toBeInTheDocument();
    expect(screen.getByText('2s left')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Pause' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeInTheDocument();
  });

  it('offers retry and remove for finished jobs, and sends the action', async () => {
    const send = vi.fn(async () => null as never);
    setBackend({ invoke: send, listen: async () => () => undefined });
    render(JobCard, { job: job({ status: 'failed', finishedAt: 10 }) });
    expect(screen.getAllByText(/Completed with errors/).length).toBeGreaterThan(0);
    await fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(send).toHaveBeenCalledWith('job_action', { jobId: 'job-1', action: 'retry' });
    expect(screen.getByRole('button', { name: 'Remove' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Pause' })).not.toBeInTheDocument();
  });

  it('says when everything was already downloaded and can fetch it again', async () => {
    const send = vi.fn(async () => null as never);
    setBackend({ invoke: send, listen: async () => () => undefined });
    const stats = { ...job().stats, total: 3, done: 0, failed: 0, skipped: 3, already: 3 };
    render(JobCard, { job: job({ status: 'done', finishedAt: 10, stats }) });
    expect(screen.getByText('3 already downloaded')).toBeInTheDocument();
    expect(
      screen.getByText('Nothing new: all 3 files are already in your download folder.'),
    ).toBeInTheDocument();
    expect(screen.queryByText('3 skipped')).not.toBeInTheDocument();
    await fireEvent.click(screen.getByRole('button', { name: /Download again/ }));
    expect(send).toHaveBeenCalledWith('job_action', { jobId: 'job-1', action: 'redownload' });
  });

  it('shows scanning progress and friendly errors', () => {
    const empty = { ...job().stats, total: 0, done: 0, failed: 0, skipped: 0, active: 0 };
    render(JobCard, {
      job: job({
        status: 'resolving',
        stats: empty,
        scan: { pages: 2, posts: 100, matched: 0 },
        error: 'nothing-found',
      }),
    });
    expect(screen.getByText('Page 2, 100 posts found')).toBeInTheDocument();
    expect(screen.getByText('No posts matched, so nothing was downloaded.')).toBeInTheDocument();
  });

  it('shows downloads while a creator is still being scanned', () => {
    render(JobCard, {
      job: job({ status: 'resolving', scan: { pages: 3, posts: 150, matched: 40 } }),
    });
    expect(screen.getByText('1 of 4 done')).toBeInTheDocument();
    expect(screen.getByText(/still looking up posts, 150 so far/)).toBeInTheDocument();
  });

  it('describes backend errors in words', () => {
    render(JobCard, { job: job({ status: 'failed', error: 'HTTP 404' }) });
    expect(screen.getByText('Not on the server (HTTP 404)')).toBeInTheDocument();
  });
});

describe('VirtualList', () => {
  it('renders the block in view and one on each side', async () => {
    vi.stubGlobal(
      'ResizeObserver',
      class {
        observe() {}
        disconnect() {}
      },
    );
    // render() sees the list's items as unknown.
    const items: unknown[] = Array.from({ length: 1000 }, (_, i) => ({ id: `p${i}` }));
    const id = (item: unknown) => (item as { id: string }).id;
    const row = createRawSnippet<[unknown, number]>((item) => ({
      render: () => `<span class="item">${id(item())}</span>`,
    }));
    const { container } = render(VirtualList, { items, rowHeight: 20, key: id, row });
    const shown = () => [...container.querySelectorAll('.item')].map((e) => e.textContent);
    // Blocks of 50 rows (1,000 px): the first two at the top.
    expect(shown()).toHaveLength(100);
    expect(shown()[0]).toBe('p0');
    const viewport = container.querySelector('.viewport') as HTMLElement;
    Object.defineProperty(viewport, 'scrollTop', { value: 10_000, configurable: true });
    await fireEvent.scroll(viewport);
    // Row 500 is in the 11th block: the 10th to the 12th are there.
    expect(shown()).toHaveLength(150);
    expect(shown()[0]).toBe('p450');
    expect(shown()[149]).toBe('p599');
    vi.unstubAllGlobals();
  });
});
