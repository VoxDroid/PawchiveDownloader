import { render, screen, waitFor } from '@testing-library/svelte';
import { flushSync } from 'svelte';
import { describe, expect, it, vi } from 'vitest';
import { setBackend } from '../../src/lib/api';
import type { Gallery, JobSummary } from '../../src/lib/types';
import { app } from '../../src/ui/state/app.svelte';
import LibraryPage from '../../src/features/library/LibraryPage.svelte';

const empty: Gallery = { creators: [], posts: [], images: 0, videos: 0, bytes: 0, missing: 0 };

describe('Library', () => {
  it('reads the library again when a download finishes', async () => {
    const answers: Record<string, unknown> = { library_media: empty, list_watch: [] };
    const calls = vi.fn(async (command: string) => answers[command] ?? null);
    setBackend({ invoke: calls as never, listen: async () => () => undefined });
    // The page scrolls in the app's main area.
    const target = document.body.appendChild(document.createElement('main'));
    render(LibraryPage, { target });
    await screen.findByText('Your library is empty');
    const reads = () => calls.mock.calls.filter(([c]) => c === 'library_media').length;
    expect(reads()).toBe(1);
    app.jobs = [{ id: 'j', status: 'done', finishedAt: 5 } as JobSummary];
    flushSync();
    await waitFor(() => expect(reads()).toBe(2));
    // A running download changes nothing.
    app.jobs = [...app.jobs, { id: 'k', status: 'running', finishedAt: null } as JobSummary];
    flushSync();
    await new Promise((r) => setTimeout(r, 50));
    expect(reads()).toBe(2);
    app.jobs = [];
  });
});
