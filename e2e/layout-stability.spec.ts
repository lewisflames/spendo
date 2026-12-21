import type { Page } from '@playwright/test';
import { DEMO, DEMO_PAGES } from './demo-pages';
import { type BackendDelays, expect, mockBackend, test } from './fixtures';
import { cardTitle, expectSettled, ROUTES, type Visit } from './routes';
import { TODAY } from './screenshots/demo-book';

/**
 * Layout-stability regression suite: visits every route in `e2e/routes.ts`
 * under staggered real-world IPC delays and verifies low CLS (Chromium) and
 * stable page-header / KPI geometry (Chromium + WebKit).
 */

test.use({ viewport: { width: 1200, height: 800 } });
test.describe.configure({ timeout: 60_000 });

const STAGGERED_DELAYS: BackendDelays = {
  bootstrap_session: 40,
  fetch_active_book: 15,
  fetch_home_data: 30,
  fetch_title_bar: 45,
  fetch_book_holder: 50,
  fetch_budget_date_range: 60,
  fetch_account_list: 65,
  fetch_holding_meta: 65,
  get_book_settings: 70,
  fetch_allocation_targets: 75,
  fetch_accounts: 85,
  fetch_account_overview: 85,
  fetch_symbol_overrides: 85,
  fetch_reconcile_info: 90,
  fetch_transaction: 90,
  fetch_pnl_report: 95,
  fetch_payees: 100,
  fetch_holding_overview: 105,
  fetch_tags: 110,
  fetch_import_rules: 110,
  fetch_reconcile_summaries: 110,
  fetch_nav_badges: 115,
  fetch_budget_detail: 115,
  fetch_transactions: 120,
  fetch_account_transactions: 120,
  fetch_spending_report: 120,
  fetch_tax_summary: 120,
  fetch_balance_sheet: 120,
  fetch_realized_gains: 120,
  fetch_portfolio_data: 125,
  fetch_holding_transactions: 135,
  fetch_backups: 130,
  fetch_budget_vs_actual: 135,
  fetch_schedules: 145,
  fetch_transit_check: 145,
  fetch_net_worth_trend: 150,
  fetch_reconcile_statements: 155,
  fetch_attachments: 160,
  fetch_pnl_trend: 165,
  fetch_account_balance_trend: 165,
  defaultMs: 35
};

interface ShiftEntry {
  value: number;
  sources: string[];
}

interface BoxMetrics {
  firstY: number;
  firstX: number;
  firstH: number;
  maxDeltaY: number;
  maxDeltaX: number;
  maxDeltaH: number;
}

interface StabilityReport {
  clsSupported: boolean;
  cls: number;
  shifts: ShiftEntry[];
  header: BoxMetrics | null;
  firstKpi: BoxMetrics | null;
  settingsNav: BoxMetrics | null;
}

async function installStabilityObserver(page: Page) {
  await page.addInitScript(() => {
    const clsSupported =
      typeof PerformanceObserver !== 'undefined' &&
      Array.isArray(PerformanceObserver.supportedEntryTypes) &&
      PerformanceObserver.supportedEntryTypes.includes('layout-shift');

    const shifts: ShiftEntry[] = [];
    let cls = 0;

    if (clsSupported) {
      const describeNode = (node: Node | null): string => {
        if (!(node instanceof Element)) return 'unknown';
        const tag = node.tagName.toLowerCase();
        const slot = node.getAttribute('data-slot');
        const id = node.id ? `#${node.id}` : '';
        return `${tag}${id}${slot ? `[data-slot="${slot}"]` : ''}`;
      };
      const obs = new PerformanceObserver((list) => {
        for (const raw of list.getEntries()) {
          const entry = raw as PerformanceEntry & {
            value: number;
            hadRecentInput: boolean;
            sources?: { node: Node | null }[];
          };
          if (entry.hadRecentInput || entry.value <= 0) continue;
          cls += entry.value;
          shifts.push({
            value: Math.round(entry.value * 10000) / 10000,
            sources: (entry.sources ?? []).map((s) => describeNode(s.node))
          });
        }
      });
      obs.observe({ type: 'layout-shift', buffered: true });
    }

    const track = (current: BoxMetrics | null, el: Element | null): BoxMetrics | null => {
      if (!el) return current;
      const r = el.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) return current;
      if (!current) {
        return {
          firstY: r.top,
          firstX: r.left,
          firstH: r.height,
          maxDeltaY: 0,
          maxDeltaX: 0,
          maxDeltaH: 0
        };
      }
      return {
        ...current,
        maxDeltaY: Math.max(current.maxDeltaY, Math.abs(r.top - current.firstY)),
        maxDeltaX: Math.max(current.maxDeltaX, Math.abs(r.left - current.firstX)),
        maxDeltaH: Math.max(current.maxDeltaH, Math.abs(r.height - current.firstH))
      };
    };

    let header: BoxMetrics | null = null;
    let firstKpi: BoxMetrics | null = null;
    let settingsNav: BoxMetrics | null = null;
    let running = true;

    const sample = () => {
      // Wait for app.css to apply in Vite dev (production builds block paint on CSS).
      if (getComputedStyle(document.documentElement).getPropertyValue('--page-padding').trim()) {
        header = track(header, document.querySelector('[data-slot="page-header"]'));
        firstKpi = track(firstKpi, document.querySelector('[data-slot="kpi-card"]'));
        settingsNav = track(
          settingsNav,
          document.querySelector('nav[aria-label="Settings sections"]')
        );
      }
      if (running) requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);

    Object.assign(window, {
      __readStabilityReport: (stop = true): StabilityReport => {
        if (stop) running = false;
        sample();
        return {
          clsSupported,
          cls: Math.round(cls * 10000) / 10000,
          shifts,
          header,
          firstKpi,
          settingsNav
        };
      }
    });
  });
}

async function openStaggered(page: Page, visit: Visit, extraStorage: Record<string, string> = {}) {
  await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await mockBackend(page, { ...DEMO_PAGES, ...visit.mocks }, visit.plugins, {
    delays: STAGGERED_DELAYS
  });
  const storageEntries: [string, string][] = [
    ...Object.entries(visit.localStorage ?? {}).map(([k, v]): [string, string] => [
      k,
      JSON.stringify(v)
    ]),
    ...Object.entries(extraStorage)
  ];
  await page.addInitScript((entries: [string, string][]) => {
    for (const [key, value] of entries) localStorage.setItem(key, value);
  }, storageEntries);
  await installStabilityObserver(page);
  await page.goto(visit.url);
  await expectSettled(page, visit.ready(page));
  // Allow one extra frame after settle so late observers flush.
  await page.evaluate(
    () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
  );
  return page.evaluate(() =>
    (window as unknown as { __readStabilityReport: () => StabilityReport }).__readStabilityReport()
  );
}

const MAX_CLS = 0.02;
const MAX_BOX_DELTA_PX = 2;

for (const visit of Object.values(ROUTES).flat()) {
  // Notice banners intentionally appear after read-only/sync checks resolve.
  if (visit.name === 'overview, read-only with a collapsed sidebar') continue;

  test(`${visit.name} stays visually stable under staggered IPC`, async ({ page }) => {
    const isBookless = visit.name === 'welcome';
    const report = await openStaggered(page, visit, {
      'spendo-last-book-open': isBookless ? '0' : '1'
    });

    if (report.clsSupported) {
      expect(
        report.cls,
        `${visit.name} CLS=${report.cls} shifts=${JSON.stringify(report.shifts)}`
      ).toBeLessThanOrEqual(MAX_CLS);
    }
    if (report.header) {
      expect(
        report.header.maxDeltaY,
        `${visit.name} page header jumped vertically by ${report.header.maxDeltaY}px`
      ).toBeLessThanOrEqual(MAX_BOX_DELTA_PX);
      expect(
        report.header.maxDeltaX,
        `${visit.name} page header jumped horizontally by ${report.header.maxDeltaX}px`
      ).toBeLessThanOrEqual(MAX_BOX_DELTA_PX);
    }
    if (report.firstKpi) {
      expect(
        report.firstKpi.maxDeltaY,
        `${visit.name} first KPI card jumped vertically by ${report.firstKpi.maxDeltaY}px`
      ).toBeLessThanOrEqual(MAX_BOX_DELTA_PX);
    }
  });
}

test('reconcile checkboxes do not shift the table vertically', async ({ page }) => {
  await openStaggered(page, ROUTES['/reconcile/[guid]'][0], { 'spendo-last-book-open': '1' });
  const table = page.locator('[data-slot="table-container"]').first();
  const before = await table.boundingBox();
  expect(before).not.toBeNull();

  // Fill exact target ending balance (150 = 1500 - 1350) so clean/balanced has
  // no status text, then toggle a checkbox to transition dirty <-> balanced.
  await page.getByLabel('Ending balance').fill('150');
  const afterFill = await table.boundingBox();
  expect(Math.abs(afterFill!.y - before!.y)).toBeLessThanOrEqual(1);

  const salary = page.getByRole('checkbox', { name: 'Mark Salary cleared' });
  await salary.click();
  const afterTick = await table.boundingBox();
  expect(Math.abs(afterTick!.y - before!.y)).toBeLessThanOrEqual(1);

  await salary.click();
  const afterUntick = await table.boundingBox();
  expect(Math.abs(afterUntick!.y - before!.y)).toBeLessThanOrEqual(1);
});

test('overview chart range buttons keep stable width on click', async ({ page }) => {
  await openStaggered(page, ROUTES['/'][0], { 'spendo-last-book-open': '1' });
  const group = page.getByRole('group', { name: 'Chart date range' });
  const before = await group.boundingBox();
  expect(before).not.toBeNull();

  await group.getByRole('button', { name: 'Show last 1Y' }).click();
  const after1Y = await group.boundingBox();
  expect(Math.abs(after1Y!.width - before!.width)).toBeLessThanOrEqual(1);

  await group.getByRole('button', { name: 'Show last 5Y' }).click();
  const after5Y = await group.boundingBox();
  expect(Math.abs(after5Y!.width - before!.width)).toBeLessThanOrEqual(1);
});

test.describe('Linux custom title bar cold boot', () => {
  test.use({
    userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)'
  });

  test('Linux custom title bar hint prevents search bar shift on cold boot', async ({ page }) => {
    await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
    await mockBackend(
      page,
      {
        ...DEMO_PAGES,
        fetch_title_bar: { configurable: true, style: 'custom', current: 'custom' }
      },
      {},
      {
        delays: { bootstrap_session: 120, fetch_title_bar: 120, fetch_home_data: 30, defaultMs: 25 }
      }
    );
    await page.addInitScript(() => {
      type Invoke = (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
      const internals = (window as unknown as Record<string, { invoke: Invoke }>)
        .__TAURI_INTERNALS__;
      const invoke = internals.invoke;
      Object.assign(window, { isTauri: true });
      internals.invoke = async (cmd, args) => {
        if (cmd.startsWith('plugin:')) return null;
        return invoke(cmd, args);
      };
      localStorage.setItem('spendo-last-book-open', '1');
      localStorage.setItem('spendo-title-bar-current', 'custom');
    });
    await page.goto(`/reconcile/${DEMO.account}`);
    const searchTrigger = page.getByPlaceholder('Search or jump to…');
    await expect(searchTrigger).toBeVisible();
    const initialBox = await searchTrigger.boundingBox();
    await expect(page.locator('header[data-title-bar="custom"]')).toBeVisible();
    const settledBox = await searchTrigger.boundingBox();
    expect(Math.abs(settledBox!.x - initialBox!.x)).toBeLessThanOrEqual(1);
  });
});

for (const density of ['comfortable', 'compact'] as const) {
  test(`settings sections nav stays locked vertically across every section (${density} density)`, async ({
    page
  }) => {
    await page.clock.setFixedTime(new Date(`${TODAY}T10:30:00`));
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mockBackend(page, DEMO_PAGES, {}, { delays: STAGGERED_DELAYS });
    await page.addInitScript((chosenDensity: 'comfortable' | 'compact') => {
      localStorage.setItem('spendo-last-book-open', '1');
      localStorage.setItem('spendo-settings', JSON.stringify({ density: chosenDensity }));
    }, density);
    await installStabilityObserver(page);

    const readReport = (stop = false) =>
      page.evaluate(
        (shouldStop) =>
          (
            window as unknown as {
              __readStabilityReport: (stop?: boolean) => StabilityReport;
            }
          ).__readStabilityReport(shouldStop),
        stop
      );

    await page.goto('/settings');
    await expectSettled(page, cardTitle('Appearance')(page));
    await page.evaluate(
      () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
    );

    const nav = page.getByRole('navigation', { name: 'Settings sections' });
    const firstCard = page.locator('[data-slot="card"]').first();
    const initialNav = await nav.boundingBox();
    const initialCard = await firstCard.boundingBox();
    expect(initialNav).not.toBeNull();
    expect(initialCard).not.toBeNull();
    const initialTop = initialNav!.y;
    expect(
      Math.abs(initialTop - initialCard!.y),
      `Appearance (${density}): nav top ${initialTop}px should sit flush with card top ${initialCard!.y}px`
    ).toBeLessThanOrEqual(1);

    // Stamp the mounted <nav> element so we verify +layout.svelte keeps it
    // mounted across `/settings` <-> `/settings/[section]` without remounting.
    await nav.evaluate((el) => el.setAttribute('data-nav-instance', 'initial'));

    const steps = [
      { label: 'Display', ready: cardTitle('Display') },
      { label: 'Book', ready: cardTitle('Book') },
      { label: 'Reporting', ready: cardTitle('Reporting') },
      { label: 'Import and export', ready: cardTitle('Import and export') },
      {
        label: 'Backups',
        ready: (p: Page) => p.getByRole('button', { name: 'Restore' }).first()
      },
      { label: 'Danger zone', ready: cardTitle('Danger zone') },
      { label: 'Appearance', ready: cardTitle('Appearance') }
    ];

    for (const step of steps) {
      await nav.getByRole('link', { name: step.label, exact: true }).click();
      await expectSettled(page, step.ready(page));
      await page.evaluate(
        () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
      );

      await expect(
        nav,
        `${step.label} (${density}): settings nav remounted across section navigation`
      ).toHaveAttribute('data-nav-instance', 'initial');

      const rect = await nav.boundingBox();
      const cardRect = await firstCard.boundingBox();
      expect(rect, `${step.label} (${density}): nav bounding box missing`).not.toBeNull();
      expect(cardRect, `${step.label} (${density}): card bounding box missing`).not.toBeNull();
      expect(
        Math.abs(rect!.y - initialTop),
        `${step.label} (${density}): nav top shifted from ${initialTop}px to ${rect!.y}px`
      ).toBeLessThanOrEqual(1);
      expect(
        Math.abs(rect!.y - cardRect!.y),
        `${step.label} (${density}): nav top ${rect!.y}px does not match card top ${cardRect!.y}px`
      ).toBeLessThanOrEqual(1);

      const stepReport = await readReport(false);
      if (stepReport.clsSupported) {
        expect(
          stepReport.cls,
          `${step.label} (${density}): CLS=${stepReport.cls} shifts=${JSON.stringify(stepReport.shifts)}`
        ).toBeLessThanOrEqual(MAX_CLS);
      }
    }

    const finalReport = await readReport(true);
    expect(finalReport.settingsNav).not.toBeNull();
    expect(
      finalReport.settingsNav!.maxDeltaY,
      `settings nav jumped vertically by ${finalReport.settingsNav!.maxDeltaY}px during transitions (${density})`
    ).toBeLessThanOrEqual(1);
    expect(finalReport.header).not.toBeNull();
    expect(
      finalReport.header!.maxDeltaY,
      `page header jumped vertically by ${finalReport.header!.maxDeltaY}px during transitions (${density})`
    ).toBeLessThanOrEqual(1);

    // Scrolling a tall section keeps <nav> pinned at `var(--page-padding)` below the header.
    await nav.getByRole('link', { name: 'Import and export', exact: true }).click();
    await expectSettled(page, cardTitle('Import and export')(page));
    await page.setViewportSize({ width: 1200, height: 360 });
    await page.evaluate(
      () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
    );
    const scrolled = await page.evaluate(() => {
      const main = document.getElementById('main-content');
      if (!main) return 0;
      main.scrollTop = 80;
      return main.scrollTop;
    });
    await page.evaluate(
      () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))
    );
    expect(
      scrolled,
      `Import and export (${density}) should scroll at 360px height`
    ).toBeGreaterThan(40);
    const pinnedNav = await nav.boundingBox();
    const scrolledCard = await firstCard.boundingBox();
    expect(pinnedNav).not.toBeNull();
    expect(scrolledCard).not.toBeNull();
    expect(
      Math.abs(pinnedNav!.y - initialTop),
      `scrolled nav (${density}): pinned at ${pinnedNav!.y}px instead of ${initialTop}px`
    ).toBeLessThanOrEqual(1);
    expect(
      initialCard!.y - scrolledCard!.y,
      `card (${density}) should have scrolled up while nav stayed pinned`
    ).toBeGreaterThan(40);
  });
}
