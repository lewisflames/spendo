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
  build: {
    rolldownOptions: {
      output: {
        // Coalesce shared runtime, icons and UI primitives into cohesive chunks
        // so cold startup doesn't preload dozens of sub-kilobyte files.
        codeSplitting: {
          groups: [
            {
              name: 'svelte',
              test: /[\\/]node_modules[\\/](?:svelte|@sveltejs)[\\/]/,
              priority: 60
            },
            {
              name: 'tauri',
              test: /[\\/]node_modules[\\/]@tauri-apps[\\/]/,
              priority: 55
            },
            {
              name: 'lucide-icons',
              test: /[\\/]node_modules[\\/]@lucide[\\/]svelte[\\/]/,
              priority: 50
            },
            {
              name: 'app-core',
              test: /[\\/](?:src[\\/]lib[\\/](?:(?:stores|hooks|utils|attachments)[\\/]|(?:tauri|bindings)\.ts$)|node_modules[\\/](?:clsx|tailwind-merge|tailwind-variants|@internationalized)[\\/])/,
              priority: 45
            },
            {
              name: 'ui',
              test: /[\\/](?:node_modules[\\/](?:bits-ui[\\/](?!dist[\\/]bits[\\/](?:calendar|range-calendar|date-))|runed|svelte-toolbelt|@floating-ui|svelte-sonner)|src[\\/]lib[\\/]components[\\/]ui[\\/](?!chart[\\/]|calendar[\\/]|range-calendar[\\/]))/,
              priority: 40
            },
            {
              name: 'calendar',
              test: /[\\/](?:node_modules[\\/]bits-ui[\\/]dist[\\/]bits[\\/](?:calendar|range-calendar|date-)|src[\\/]lib[\\/]components[\\/]ui[\\/](?:calendar|range-calendar)[\\/])/,
              priority: 30
            },
            {
              name: 'charts',
              test: /[\\/](?:node_modules[\\/](?:layerchart|d3-[^\\/]+)|src[\\/]lib[\\/]components[\\/]ui[\\/]chart)[\\/]/,
              priority: 20
            }
          ]
        }
      }
    }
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
