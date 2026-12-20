import { browser } from '$app/environment';

export type Locale = 'en-US' | 'en-GB' | 'en-IE' | 'de-DE' | 'fr-FR' | 'ja-JP' | 'pt-BR' | 'es-ES';
export type Theme = 'light' | 'dark' | 'system';
export type Density = 'comfortable' | 'compact';

const ACCENT_IDS = ['zinc', 'blue', 'emerald', 'amber', 'rose', 'violet', 'custom'] as const;
export type AccentId = (typeof ACCENT_IDS)[number];

interface AppSettings {
  locale: Locale;
  theme: Theme;
  accent: AccentId;
  customPrimary: string | null;
  pageSize: number;
  /** `null` collapses it in narrow windows only (`sidebar.svelte.ts`). */
  sidebarCollapsed: boolean | null;
  density: Density;
  /** New transactions take a picked payee's last splits. */
  fillFromPayee: boolean;
  /** Look for a new release after startup and once a day (this device only). */
  autoUpdateCheck: boolean;
}

const STORAGE_KEY = 'spendo-settings';

export const PAGE_SIZE_OPTIONS = [10, 25, 50, 100] as const;

const DEFAULT_SETTINGS: AppSettings = {
  locale: 'en-IE',
  theme: 'system',
  accent: 'blue',
  customPrimary: null,
  pageSize: 25,
  sidebarCollapsed: null,
  density: 'comfortable',
  fillFromPayee: true,
  autoUpdateCheck: true
};

const LOCALES: readonly string[] = [
  'en-US',
  'en-GB',
  'en-IE',
  'de-DE',
  'fr-FR',
  'ja-JP',
  'pt-BR',
  'es-ES'
];

function isAccentId(v: unknown): v is AccentId {
  return typeof v === 'string' && (ACCENT_IDS as readonly string[]).includes(v);
}

function isHexColor(v: unknown): v is string {
  return typeof v === 'string' && /^#[0-9a-fA-F]{6}$/.test(v);
}

function isHexColorOrNull(v: unknown): v is string | null {
  return v === null || isHexColor(v);
}

type Rgb = readonly [number, number, number];

function parseHexRgb(hex: string): Rgb {
  return [
    parseInt(hex.slice(1, 3), 16) / 255,
    parseInt(hex.slice(3, 5), 16) / 255,
    parseInt(hex.slice(5, 7), 16) / 255
  ];
}

function relativeLuminance([r, g, b]: Rgb): number {
  const lin = (c: number) => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrastRatio(a: Rgb, b: Rgb): number {
  const la = relativeLuminance(a);
  const lb = relativeLuminance(b);
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function mixRgb(a: Rgb, pct: number, b: Rgb): Rgb {
  const t = pct / 100;
  return [a[0] * t + b[0] * (1 - t), a[1] * t + b[1] * (1 - t), a[2] * t + b[2] * (1 - t)];
}

// Reference sRGB approximations of the light and dark surfaces in `src/app.css`
// so custom `--primary-text` clears >= 4.8:1 contrast on cards, sidebar, muted
// surfaces and its own `--primary-soft` tint in both themes.
const LIGHT_FG_RGB: Rgb = [0.039, 0.055, 0.082];
const DARK_FG_RGB: Rgb = [0.933, 0.941, 0.957];
const LIGHT_REF_SURFACES: readonly Rgb[] = [
  [0.922, 0.933, 0.949], // --sidebar
  [1, 1, 1] // --card
];
const DARK_REF_SURFACES: readonly Rgb[] = [
  [0.082, 0.094, 0.125], // --card
  [0.106, 0.122, 0.157] // --muted
];

/** Readable text color (near-white or cool-slate near-black) on top of a custom hex primary. */
function customPrimaryForeground(hex: string): string {
  const rgb = parseHexRgb(hex);
  const darkInk: Rgb = [0.039, 0.055, 0.082]; // #0a0e15
  const lightInk: Rgb = [0.988, 0.988, 0.992]; // #fcfcfd
  return contrastRatio(rgb, darkInk) >= contrastRatio(rgb, lightInk) ? '#0a0e15' : '#fcfcfd';
}

/**
 * Contrast-safe `--primary-text` expression for a custom hex accent: preserves
 * as much of the chosen hex as possible while mixing toward `var(--foreground)`
 * until it reaches >= 4.8:1 across the active theme's surfaces and soft tint.
 */
function customPrimaryText(hex: string, dark: boolean): string {
  const rgb = parseHexRgb(hex);
  const fg = dark ? DARK_FG_RGB : LIGHT_FG_RGB;
  const surfaces = dark ? DARK_REF_SURFACES : LIGHT_REF_SURFACES;
  const softAlpha = dark ? 0.16 : 0.1;
  for (let pct = 100; pct >= 0; pct -= 2) {
    const candidate = mixRgb(rgb, pct, fg);
    const passes = surfaces.every(
      (surface) =>
        contrastRatio(candidate, surface) >= 4.8 &&
        contrastRatio(candidate, mixRgb(rgb, softAlpha * 100, surface)) >= 4.8
    );
    if (passes) {
      return pct === 100 ? hex : `color-mix(in srgb, ${hex} ${pct}%, var(--foreground))`;
    }
  }
  return 'var(--foreground)';
}

/** Inline `<html>` overrides for a user-picked primary: soft tint, text, rings, sidebar and chart-1 follow it. */
export function customAccentVars(hex: string, dark = false): Record<string, string> {
  const foreground = customPrimaryForeground(hex);
  const softAlpha = dark ? 16 : 10;
  return {
    '--primary': hex,
    '--primary-foreground': foreground,
    '--primary-soft': `color-mix(in srgb, ${hex} ${softAlpha}%, transparent)`,
    '--primary-text': customPrimaryText(hex, dark),
    '--ring': hex,
    '--chart-1': hex,
    '--sidebar-primary': hex,
    '--sidebar-primary-foreground': foreground,
    '--sidebar-ring': hex
  };
}

const CUSTOM_VAR_KEYS = Object.keys(customAccentVars('#000000'));

/** Reflect the accent layer on `<html>` (data attribute for presets, inline vars for custom). */
export function applyAccent(accent: AccentId, customPrimary: string | null): void {
  if (!browser) return;
  const root = document.documentElement;
  root.dataset.accent = accent;
  const dark = root.classList.contains('dark');
  const vars =
    accent === 'custom' && isHexColor(customPrimary) ? customAccentVars(customPrimary, dark) : null;
  if (vars) {
    for (const [key, value] of Object.entries(vars)) root.style.setProperty(key, value);
  } else {
    for (const key of CUSTOM_VAR_KEYS) root.style.removeProperty(key);
  }
}

function loadSettings(): AppSettings {
  if (!browser) return DEFAULT_SETTINGS;
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (!stored) return DEFAULT_SETTINGS;
    // Validate per key: hand-edited or corrupt storage must not inject values
    // that would throw in Intl.NumberFormat or break Select bindings.
    const parsed: unknown = JSON.parse(stored);
    if (typeof parsed !== 'object' || parsed === null) return DEFAULT_SETTINGS;
    const raw = parsed as Record<string, unknown>;
    const pick = <T>(value: unknown, fallback: T, valid: (v: unknown) => v is T): T =>
      valid(value) ? value : fallback;
    const isLocale = (v: unknown): v is Locale => typeof v === 'string' && LOCALES.includes(v);
    const isTheme = (v: unknown): v is Theme => v === 'light' || v === 'dark' || v === 'system';
    const isPageSize = (v: unknown): v is number =>
      PAGE_SIZE_OPTIONS.includes(v as (typeof PAGE_SIZE_OPTIONS)[number]);
    const isDensity = (v: unknown): v is Density => v === 'comfortable' || v === 'compact';
    return {
      locale: pick(raw.locale, DEFAULT_SETTINGS.locale, isLocale),
      theme: pick(raw.theme, DEFAULT_SETTINGS.theme, isTheme),
      accent: pick(raw.accent, DEFAULT_SETTINGS.accent, isAccentId),
      customPrimary: pick(raw.customPrimary, DEFAULT_SETTINGS.customPrimary, isHexColorOrNull),
      pageSize: pick(raw.pageSize, DEFAULT_SETTINGS.pageSize, isPageSize),
      sidebarCollapsed:
        typeof raw.sidebarCollapsed === 'boolean' || raw.sidebarCollapsed === null
          ? raw.sidebarCollapsed
          : DEFAULT_SETTINGS.sidebarCollapsed,
      density: pick(raw.density, DEFAULT_SETTINGS.density, isDensity),
      fillFromPayee:
        typeof raw.fillFromPayee === 'boolean' ? raw.fillFromPayee : DEFAULT_SETTINGS.fillFromPayee,
      autoUpdateCheck:
        typeof raw.autoUpdateCheck === 'boolean'
          ? raw.autoUpdateCheck
          : DEFAULT_SETTINGS.autoUpdateCheck
    };
  } catch {
    // ignore
  }
  return DEFAULT_SETTINGS;
}

export const appSettings = $state({ value: loadSettings() });

export function saveSettings(partial: Partial<AppSettings>) {
  appSettings.value = { ...appSettings.value, ...partial };
  if (!browser) return;
  localStorage.setItem(STORAGE_KEY, JSON.stringify(appSettings.value));
}

/** Page-size change shared by every paginated list: persist + jump to page 1. */
export function applyPageSize(size: number, setPage: (page: number) => void): void {
  saveSettings({ pageSize: size });
  setPage(1);
}

/** Reflect the density layer on `<html>` (compact tightens page spacing). */
export function applyDensity(density: Density): void {
  if (!browser) return;
  document.documentElement.classList.toggle('compact', density === 'compact');
}

/** Restore every preference to its default (does not touch imported data). */
export function resetSettings() {
  saveSettings({ ...DEFAULT_SETTINGS });
}

/** Resolve the effective light/dark for the current OS preference. */
export function resolveTheme(theme: Theme): 'light' | 'dark' {
  if (theme !== 'system') return theme;
  if (!browser) return 'light';
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

/** Toggle to the opposite explicit theme (leaves 'system' mode). */
export function toggleTheme(): void {
  saveSettings({ theme: resolveTheme(appSettings.value.theme) === 'dark' ? 'light' : 'dark' });
}
