import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { runInNewContext } from 'node:vm';
import { describe, expect, it, vi } from 'vitest';

vi.mock('$app/environment', () => ({ browser: false }));

import { customAccentVars } from './settings.svelte';

const BOOTSTRAP_SRC = readFileSync(
  fileURLToPath(new URL('../../../static/theme-bootstrap.js', import.meta.url)),
  'utf8'
);

function runThemeBootstrap(settings: Record<string, unknown>): Record<string, string> {
  const vars: Record<string, string> = {};
  const root = {
    classList: { toggle: () => {} },
    style: {
      colorScheme: '',
      setProperty: (k: string, v: string) => {
        vars[k] = v;
      }
    },
    dataset: {} as Record<string, string>,
    lang: ''
  };
  runInNewContext(BOOTSTRAP_SRC, {
    localStorage: { getItem: () => JSON.stringify(settings) },
    document: { documentElement: root },
    window: { matchMedia: () => ({ matches: false }) }
  });
  return vars;
}

describe('customAccentVars', () => {
  it('emits primary-soft and primary-text alongside the core accent tokens', () => {
    const light = customAccentVars('#2657d6', false);
    expect(light['--primary']).toBe('#2657d6');
    expect(light['--primary-foreground']).toBe('#fcfcfd');
    expect(light['--primary-soft']).toBe('color-mix(in srgb, #2657d6 10%, transparent)');
    expect(light['--primary-text']).toMatch(
      /^#2657d6$|^color-mix\(in srgb, #2657d6 \d+%, var\(--foreground\)\)$/
    );
    expect(light['--sidebar-primary']).toBe('#2657d6');
    expect(light['--sidebar-primary-foreground']).toBe('#fcfcfd');

    const dark = customAccentVars('#2657d6', true);
    expect(dark['--primary-soft']).toBe('color-mix(in srgb, #2657d6 16%, transparent)');
    expect(dark['--primary-text']).toMatch(
      /^color-mix\(in srgb, #2657d6 \d+%, var\(--foreground\)\)$/
    );
  });

  it('picks dark foreground ink on bright custom hexes and light ink on dark hexes', () => {
    expect(customAccentVars('#facc15', false)['--primary-foreground']).toBe('#0a0e15');
    expect(customAccentVars('#1e3a8a', false)['--primary-foreground']).toBe('#fcfcfd');
  });

  it('keeps high-contrast custom hexes pure when they already clear the threshold', () => {
    expect(customAccentVars('#1e3a8a', false)['--primary-text']).toBe('#1e3a8a');
    expect(customAccentVars('#facc15', true)['--primary-text']).toBe('#facc15');
  });

  it('mixes low-contrast extremes toward var(--foreground) in each theme', () => {
    expect(customAccentVars('#ffffff', false)['--primary-text']).toContain('var(--foreground)');
    expect(customAccentVars('#000000', true)['--primary-text']).toContain('var(--foreground)');
  });

  it('matches static/theme-bootstrap.js pre-hydration overrides across themes', () => {
    for (const hex of ['#2657d6', '#facc15', '#1e3a8a', '#ffffff', '#000000']) {
      for (const theme of ['light', 'dark'] as const) {
        const expected = customAccentVars(hex, theme === 'dark');
        const actual = runThemeBootstrap({ theme, accent: 'custom', customPrimary: hex });
        expect(actual).toEqual(expected);
      }
    }
  });
});
