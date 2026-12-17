/** Lowercase without accents, so “victor” finds both Victor and Víctor. */
export function foldForSearch(text: string): string {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
}

/** Whether `text` contains `query` (already folded), ignoring case and accents. */
export function matchesFolded(text: string, foldedQuery: string): boolean {
  return foldedQuery === '' || foldForSearch(text).includes(foldedQuery);
}
