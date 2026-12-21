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
        // Coalesce shared runtime, core app logic and layout UI shell into cohesive
        // chunks while keeping route-only icons, calendar/@internationalized,
        // optional Tauri plugins and route-only widgets out of cold startup.
        codeSplitting: {
          groups: [
            {
              name: 'svelte',
              test: /[\\/]node_modules[\\/](?:svelte|@sveltejs)[\\/]/,
              priority: 60
            },
            {
              name: 'tauri',
              test: /[\\/]node_modules[\\/]@tauri-apps[\\/](?!plugin-updater|plugin-process)/,
              priority: 55
            },
            {
              name: 'app-core',
              test: /[\\/](?:src[\\/]lib[\\/](?:(?:stores|attachments)[\\/]|hooks[\\/](?!(?:use-report-date-range|use-book-default-period)\.svelte\.ts$)|utils[\\/](?!(?:date-utils\.svelte|date-range-presets)\.[jt]s$)|(?:tauri|bindings|utils)\.ts$)|node_modules[\\/](?:clsx|tailwind-merge|tailwind-variants)[\\/])/,
              priority: 50
            },
            {
              name: 'ui-shell',
              test: /[\\/](?:node_modules[\\/](?:bits-ui[\\/]dist[\\/](?:bits[\\/](?:dropdown-menu|menu|command|dialog|utilities)|internal[\\/](?!date-time[\\/])|shared)|runed|svelte-toolbelt|@floating-ui|svelte-sonner)|src[\\/]lib[\\/]components[\\/]ui[\\/](?:button|sidebar|sonner|dropdown-menu|command|dialog|separator|skeleton)[\\/])/,
              priority: 40
            },
            {
              name: 'ui-widgets',
              test: /[\\/](?:node_modules[\\/]bits-ui[\\/]dist[\\/](?!bits[\\/](?:calendar|range-calendar|date-|time-)|internal[\\/]date-time[\\/])|src[\\/]lib[\\/]components[\\/]ui[\\/](?!chart[\\/]|calendar[\\/]|range-calendar[\\/]))/,
              priority: 35
            },
            {
              name: 'date-intl',
              test: /[\\/](?:node_modules[\\/]@internationalized[\\/]|src[\\/]lib[\\/](?:utils[\\/](?:date-utils\.svelte|date-range-presets)\.[jt]s$|hooks[\\/](?:use-report-date-range|use-book-default-period)\.svelte\.ts$))/,
              priority: 28
            },
            {
              name: 'calendar',
              test: /[\\/](?:node_modules[\\/]bits-ui[\\/]dist[\\/](?:bits[\\/](?:calendar|range-calendar|date-|time-)|internal[\\/]date-time[\\/])|src[\\/]lib[\\/]components[\\/]ui[\\/](?:calendar|range-calendar)[\\/])/,
              priority: 25
            },
            {
              // Coalesce eager SVG chart runtime without pulling LayerChart's
              // lazy-loaded Voronoi/Geo/Canvas/Annotations/Brush/Transform chunks
              // back into the main charts bundle.
              name: 'charts',
              test: /[\\/](?:node_modules[\\/](?:layerchart[\\/]dist[\\/](?!components[\\/](?:Voronoi|Points|Labels|Legend|BrushContext|TransformContext|Annotation|Pattern|geo|charts[\\/](?:ChartAnnotations|DefaultTooltip)|[^\\/]+[\\/][^\\/]+\.(?:canvas|html)\.svelte)|contexts[\\/]canvas|states[\\/]geo)|d3-(?!geo|delaunay|quadtree)[^\\/]+)|src[\\/]lib[\\/]components[\\/]ui[\\/]chart)[\\/]/,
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
