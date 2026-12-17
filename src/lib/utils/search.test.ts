import { describe, expect, it } from 'vitest';
import { foldForSearch, matchesFolded } from './search';

describe('foldForSearch', () => {
  it('drops accents and case', () => {
    expect(foldForSearch('Víctor ÑANDÚ')).toBe('victor nandu');
  });
});

describe('matchesFolded', () => {
  it('matches across accents and case', () => {
    expect(matchesFolded('Café Central', foldForSearch('cafe'))).toBe(true);
    expect(matchesFolded('Bakery', foldForSearch('cafe'))).toBe(false);
  });

  it('matches everything with an empty query', () => {
    expect(matchesFolded('Anything', '')).toBe(true);
  });
});
