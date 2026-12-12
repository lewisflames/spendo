import tailwindcss from '@tailwindcss/vite';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  plugins: [tailwindcss(), sveltekit()],
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true
  },
  optimizeDeps: {
    // Only imported from `src/hooks.client.ts`, which the dependency scan
    // skips: found late, it would reload the page under the first e2e tests.
    include: ['@tauri-apps/plugin-log']
  },
  test: {
    // Pure-helper unit tests only (no component rendering): colocated
    // `*.test.ts` next to the module, Node environment.
    include: ['src/**/*.test.ts', 'scripts/**/*.test.ts'],
    environment: 'node'
  }
});
