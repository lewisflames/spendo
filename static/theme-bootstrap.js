// Applies the persisted theme + locale + accent before SvelteKit hydrates to
// avoid a light-mode flash. Loaded as an external file because the app CSP
// only allows 'self' scripts. Keep in sync with $lib/stores/settings.svelte.ts.
(function () {
  try {
    var stored = JSON.parse(localStorage.getItem('spendo-settings') || '{}');
    var theme =
      stored.theme === 'light' || stored.theme === 'dark' || stored.theme === 'system'
        ? stored.theme
        : 'system';
    var dark =
      theme === 'dark' ||
      (theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches);
    var root = document.documentElement;
    root.classList.toggle('dark', dark);
    // Compact is the only density toggle; keep in sync with applyDensity().
    root.classList.toggle('compact', stored.density === 'compact');
    root.style.colorScheme = dark ? 'dark' : 'light';
    if (typeof stored.locale === 'string' && stored.locale) root.lang = stored.locale;
    var accents = ['zinc', 'blue', 'emerald', 'amber', 'rose', 'violet', 'custom'];
    var accent = accents.indexOf(stored.accent) >= 0 ? stored.accent : 'blue';
    root.dataset.accent = accent;
    var custom = typeof stored.customPrimary === 'string' ? stored.customPrimary : null;
    if (accent === 'custom' && custom && /^#[0-9a-fA-F]{6}$/.test(custom)) {
      var rgb = [
        parseInt(custom.slice(1, 3), 16) / 255,
        parseInt(custom.slice(3, 5), 16) / 255,
        parseInt(custom.slice(5, 7), 16) / 255
      ];
      var lin = function (c) {
        return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
      };
      var lum = function (color) {
        return 0.2126 * lin(color[0]) + 0.7152 * lin(color[1]) + 0.0722 * lin(color[2]);
      };
      var contrast = function (a, b) {
        var la = lum(a);
        var lb = lum(b);
        return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
      };
      var mix = function (a, pct, b) {
        var t = pct / 100;
        return [a[0] * t + b[0] * (1 - t), a[1] * t + b[1] * (1 - t), a[2] * t + b[2] * (1 - t)];
      };
      var darkInk = [0.039, 0.055, 0.082];
      var lightInk = [0.988, 0.988, 0.992];
      var foreground = contrast(rgb, darkInk) >= contrast(rgb, lightInk) ? '#0a0e15' : '#fcfcfd';
      var softAlpha = dark ? 16 : 10;
      var fg = dark ? [0.933, 0.941, 0.957] : darkInk;
      var surfaces = dark
        ? [
            [0.082, 0.094, 0.125],
            [0.106, 0.122, 0.157]
          ]
        : [
            [0.922, 0.933, 0.949],
            [1, 1, 1]
          ];
      var primaryText = 'var(--foreground)';
      for (var pct = 100; pct >= 0; pct -= 2) {
        var candidate = mix(rgb, pct, fg);
        var passes = true;
        for (var i = 0; i < surfaces.length; i++) {
          if (
            contrast(candidate, surfaces[i]) < 4.8 ||
            contrast(candidate, mix(rgb, softAlpha, surfaces[i])) < 4.8
          ) {
            passes = false;
            break;
          }
        }
        if (passes) {
          primaryText =
            pct === 100 ? custom : 'color-mix(in srgb, ' + custom + ' ' + pct + '%, var(--foreground))';
          break;
        }
      }
      root.style.setProperty('--primary', custom);
      root.style.setProperty('--primary-foreground', foreground);
      root.style.setProperty('--primary-soft', 'color-mix(in srgb, ' + custom + ' ' + softAlpha + '%, transparent)');
      root.style.setProperty('--primary-text', primaryText);
      root.style.setProperty('--ring', custom);
      root.style.setProperty('--chart-1', custom);
      root.style.setProperty('--sidebar-primary', custom);
      root.style.setProperty('--sidebar-primary-foreground', foreground);
      root.style.setProperty('--sidebar-ring', custom);
    }
  } catch {
    /* malformed settings: fall back to system */
  }
})();
