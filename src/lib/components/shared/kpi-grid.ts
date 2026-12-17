/**
 * Grid classes for a row of KPI cards: two-up from a narrow main column (the
 * minimum window with the sidebar expanded), all in one row once they fit.
 */
export const KPI_GRID = {
  3: 'grid grid-cols-1 gap-6 @md:grid-cols-2 @2xl:grid-cols-3',
  4: 'grid grid-cols-1 gap-6 @md:grid-cols-2 @4xl:grid-cols-4'
} as const;

/**
 * Four cards that go to one row sooner, for pages where what follows them must
 * stay above the fold (the account register).
 */
export const KPI_GRID_SHORT_4 = 'grid grid-cols-1 gap-6 @md:grid-cols-2 @3xl:grid-cols-4';

export type KpiGridCount = keyof typeof KPI_GRID;
