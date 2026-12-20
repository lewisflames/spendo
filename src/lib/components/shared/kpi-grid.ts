/**
 * Unified hairline-divided KPI strip container classes: one crisp bordered card
 * divided by subtle hairlines, wrapping two-up on narrow `@container` widths
 * (the minimum window with the sidebar expanded) and all in one row once they fit.
 */
const KPI_STRIP_BASE =
  'grid grid-cols-1 overflow-hidden rounded-xl border border-border bg-card shadow-2xs [&>*]:border-border-subtle [&>*:not(:first-child)]:border-t';

export const KPI_GRID = {
  3: `${KPI_STRIP_BASE} @md:grid-cols-2 @md:[&>*:nth-child(2)]:border-t-0 @md:[&>*:nth-child(2)]:border-l @md:[&>*:nth-child(3)]:col-span-2 @2xl:grid-cols-3 @2xl:[&>*:not(:first-child)]:border-t-0 @2xl:[&>*:not(:first-child)]:border-l @2xl:[&>*:nth-child(3)]:col-span-1`,
  4: `${KPI_STRIP_BASE} @md:grid-cols-2 @md:[&>*:nth-child(2)]:border-t-0 @md:[&>*:nth-child(even)]:border-l @4xl:grid-cols-4 @4xl:[&>*:not(:first-child)]:border-t-0 @4xl:[&>*:not(:first-child)]:border-l`
} as const;

/**
 * Four cards that go to one row sooner, for pages where what follows them must
 * stay above the fold (the account register).
 */
export const KPI_GRID_SHORT_4 = `${KPI_STRIP_BASE} @md:grid-cols-2 @md:[&>*:nth-child(2)]:border-t-0 @md:[&>*:nth-child(even)]:border-l @3xl:grid-cols-4 @3xl:[&>*:not(:first-child)]:border-t-0 @3xl:[&>*:not(:first-child)]:border-l`;

export type KpiGridCount = keyof typeof KPI_GRID;
