<script lang="ts" module>
  import type { ChartConfig, THEMES } from './chart-utils.js';

  /**
   * Build inline CSS custom property declarations (`--color-<key>: <value>`) for
   * a `ChartConfig` in the active theme, avoiding dynamic `<style>` injection
   * and CSSOM stylesheet invalidations on mount/theme changes.
   */
  export function chartColorVars(
    config: ChartConfig | undefined,
    theme: keyof typeof THEMES
  ): string {
    if (!config) return '';
    const parts: string[] = [];
    for (const [key, itemConfig] of Object.entries(config)) {
      const color = itemConfig.theme?.[theme] ?? itemConfig.color;
      if (color) parts.push(`--color-${key}: ${color}`);
    }
    return parts.join('; ');
  }
</script>
