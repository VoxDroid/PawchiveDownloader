import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { svelteTesting } from '@testing-library/svelte/vite';

export default defineConfig({
  plugins: [svelte(), svelteTesting()],
  test: {
    globals: true,
    environment: 'jsdom',
    include: ['tests/unit/**/*.test.ts'],
    setupFiles: ['tests/setup.ts'],
    restoreMocks: true,
    // Loading the modules afresh takes a while on a busy computer.
    testTimeout: 20_000,
    coverage: {
      provider: 'v8',
      // The logic of the interface. Its components run in the UI tests.
      include: [
        'src/lib/**/*.ts',
        'src/ui/state/*.ts',
        'src/ui/actions/*.ts',
        'src/ui/*.ts',
        'src/ui/looks/*.ts',
      ],
      // The demo backend stands in for the Rust side in the UI tests; the
      // icons are generated.
      exclude: ['src/lib/**/*.d.ts', 'src/lib/mock.ts', 'src/ui/*.generated.ts'],
      reporter: ['text', 'text-summary', 'lcov', 'html'],
      thresholds: { 100: true },
    },
  },
});
