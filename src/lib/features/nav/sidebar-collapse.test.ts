import { describe, expect, it } from 'vitest';
import { isSidebarCollapsed, sidebarChoice, storedSidebarCollapsed } from './sidebar-collapse';

describe('isSidebarCollapsed', () => {
  it('follows the window width without a stored choice', () => {
    expect(isSidebarCollapsed(null, true)).toBe(true);
    expect(isSidebarCollapsed(null, false)).toBe(false);
  });

  it('keeps a stored choice at any width', () => {
    expect(isSidebarCollapsed(false, true)).toBe(false);
    expect(isSidebarCollapsed(true, false)).toBe(true);
  });
});

describe('sidebar choices', () => {
  it('round-trips through the stored setting', () => {
    for (const choice of ['auto', 'expanded', 'collapsed'] as const) {
      expect(sidebarChoice(storedSidebarCollapsed(choice))).toBe(choice);
    }
  });
});
