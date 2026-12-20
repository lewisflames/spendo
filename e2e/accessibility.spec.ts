import { readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import AxeBuilder from '@axe-core/playwright';
import type { Locator, Page } from '@playwright/test';
import { expect, test } from './fixtures';
import {
  EXCLUDED,
  expectSettled,
  expectStill,
  openVisit,
  OTHER,
  ROUTES,
  type Visit
} from './routes';

/**
 * Every route, and the main dialogs and menus on them, checked with axe in
 * light and dark. `serious` and `critical` violations fail.
 */

const WIDTH = 1280;
const HEIGHT = 720;
test.use({ viewport: { width: WIDTH, height: HEIGHT } });
// A page with several dialogs takes a while on CI's runners.
test.describe.configure({ timeout: 90_000 });
// Recording one takes longer than the checks; a failure is retried on CI.
test.use({ trace: 'on-first-retry' });

/**
 * Known violations: one rule on the elements matching one selector (or inside
 * them), with the reason it stays.
 */
const EXCEPTIONS: { rule: string; selector: string; reason: string }[] = [];

/**
 * Makes the window tall enough to show everything in `root`, and the whole page
 * when `root` is part of it: axe can't measure text that a scroll container cuts
 * off. Not taller than that, because WebKit draws tall windows slowly on CI's
 * runners.
 */
async function fitWindow(page: Page, root: Locator) {
  const hidden = () =>
    root.evaluate((el) => {
      const cut = (e: Element) => e.scrollHeight - e.clientHeight;
      const main = el.closest('#main-content') ?? el.querySelector('#main-content');
      const lists = [el, ...el.querySelectorAll('*')].filter((e) =>
        /auto|scroll/.test(getComputedStyle(e).overflowY)
      );
      return {
        page: main ? cut(main) : 0,
        any: Math.max(0, main ? cut(main) : 0, ...lists.map(cut))
      };
    });
  let missing = await hidden();
  while (missing.any > 0) {
    const height = (page.viewportSize()?.height ?? HEIGHT) + missing.any;
    await page.setViewportSize({ width: WIDTH, height });
    await expectStill(page);
    const left = await hidden();
    // Only lists with a fixed height are left: a taller window shows no more of them.
    if (left.any >= missing.any) break;
    missing = left;
  }
  expect((await hidden()).page, 'part of the page is out of sight').toBeLessThanOrEqual(0);
}

/** The rules a theme can change. Both themes share the markup, so the second
 * theme runs only these. */
const COLOR_RULES = ['color-contrast', 'link-in-text-block'];

/** Switches the theme through the media query the app follows by default. */
async function switchTheme(page: Page, colorScheme: 'light' | 'dark') {
  await page.emulateMedia({ colorScheme });
  await expect(page.locator('html')).toHaveClass(
    colorScheme === 'dark' ? /\bdark\b/ : /^(?!.*\bdark\b)/
  );
}

/** Serious and critical violations in both themes, one readable line each. */
async function violations(page: Page, where: string, root?: Locator): Promise<string[]> {
  const found: string[] = [];
  await fitWindow(page, root ?? page.locator('body'));
  await root?.evaluate((el) => el.setAttribute('data-axe-root', ''));
  // Starts with the theme on screen: switching is the slow part.
  const dark = await page.evaluate(() => document.documentElement.classList.contains('dark'));
  const themes = dark ? (['dark', 'light'] as const) : (['light', 'dark'] as const);
  for (const colorScheme of themes) {
    await switchTheme(page, colorScheme);
    await expectStill(page);
    // No iframes, so axe can run in the page instead of opening a blank one
    // to merge the frames' results.
    // The page keeps axe once it has it, and sending it again takes longer than
    // a contrast check.
    const axeSource = !root && colorScheme === themes[0] ? undefined : ';';
    const axe = new AxeBuilder({ page, axeSource }).setLegacyMode();
    if (root) axe.include('[data-axe-root]');
    if (colorScheme === themes[1]) axe.withRules(COLOR_RULES);
    const results = await axe.analyze();
    // Guards against a pass that measured nothing.
    expect(
      [...results.passes, ...results.violations].map((r) => r.id),
      `${where} (${colorScheme}): no text was checked for contrast`
    ).toContain('color-contrast');
    for (const v of results.violations) {
      if (v.impact !== 'serious' && v.impact !== 'critical') continue;
      for (const node of v.nodes) {
        const target = node.target.join(' ');
        const excepted = await page.evaluate(
          ({ target, selectors }) =>
            selectors.some((s) => document.querySelector(target)?.closest(s)),
          { target, selectors: EXCEPTIONS.filter((e) => e.rule === v.id).map((e) => e.selector) }
        );
        if (excepted) continue;
        const why = [...node.any, ...node.all, ...node.none].map((c) => c.message).join('; ');
        found.push(`${where} (${colorScheme}) ${v.id}: ${target}\n    ${node.html}\n    ${why}`);
      }
    }
  }
  await root?.evaluate((el) => el.removeAttribute('data-axe-root'));
  return found;
}

async function check(page: Page, visit: Visit) {
  await openVisit(page, visit);
  const found = await violations(page, visit.name);
  for (const view of visit.views ?? []) {
    await test.step(view.name, async () => {
      await page.setViewportSize({ width: WIDTH, height: HEIGHT });
      const root = await view.open(page);
      await expectSettled(page, root);
      found.push(...(await violations(page, `${visit.name}, ${view.name}`, root)));
      if (view.close === false) return;
      await page.keyboard.press('Escape');
      await expect(root).toBeHidden();
    });
  }
  expect(found, found.join('\n\n')).toEqual([]);
}

for (const visit of [...Object.values(ROUTES).flat(), ...OTHER]) {
  test(`${visit.name} has no serious accessibility violations`, async ({ page }) => {
    await check(page, visit);
  });
}

// The other tests only see the default accent. An accent mostly changes filled
// buttons and active tinted surfaces, so this measures one per accent text token
// instead of every page again.
test('accented buttons and active nav items are readable in every accent', async ({ page }) => {
  const css = readFileSync(fileURLToPath(new URL('../src/app.css', import.meta.url)), 'utf8');
  // Zinc is the base palette and has no block of its own.
  const accents = new Set(['zinc', ...[...css.matchAll(/data-accent='(\w+)'/g)].map((m) => m[1])]);
  expect(accents.size).toBeGreaterThan(1);

  await openVisit(page, ROUTES['/accounts'][0]);
  // The element that holds each token's text, which is what axe reports.
  const labels = {
    '--primary': page.getByRole('button', { name: 'New account' }),
    '--primary-text': page
      .getByRole('link', { name: 'Accounts', exact: true })
      .getByText('Accounts')
  };
  for (const [token, label] of Object.entries(labels)) {
    await label.evaluate((el, token) => el.setAttribute('data-axe-token', token), token);
  }

  const found: string[] = [];
  let axeSource: string | undefined;
  for (const colorScheme of ['light', 'dark'] as const) {
    await switchTheme(page, colorScheme);
    for (const accent of accents) {
      await page.evaluate((accent) => (document.documentElement.dataset.accent = accent), accent);
      await expectStill(page);
      const results = await new AxeBuilder({ page, axeSource })
        .setLegacyMode()
        .include('[data-axe-token]')
        .withRules(COLOR_RULES)
        .analyze();
      axeSource = ';';
      const measured = [...results.passes, ...results.violations]
        .filter((r) => r.id === 'color-contrast')
        .flatMap((r) => r.nodes);
      for (const token of Object.keys(labels)) {
        const where = `${accent} ${token} (${colorScheme})`;
        const nodes = measured.filter((n) => n.html.includes(`data-axe-token="${token}"`));
        expect(nodes.length, `${where}: its text was not measured`).toBeGreaterThan(0);
      }
      for (const node of results.violations.flatMap((v) => v.nodes)) {
        const why = node.any.map((c) => c.message).join('; ');
        found.push(`${accent} (${colorScheme}): ${node.html}\n    ${why}`);
      }
    }
  }
  expect(found, found.join('\n\n')).toEqual([]);
});

test('every route is checked or excluded with a reason', () => {
  const root = fileURLToPath(new URL('../src/routes', import.meta.url));
  const routes = readdirSync(root, { recursive: true, encoding: 'utf8' })
    .map((file) => file.replaceAll('\\', '/'))
    .filter((file) => /(^|\/)\+page\.svelte$/.test(file))
    .map((file) => `/${file.replace(/\/?\+page\.svelte$/, '')}`);
  expect([...Object.keys(ROUTES), ...Object.keys(EXCLUDED)].sort()).toEqual(routes.sort());
});
