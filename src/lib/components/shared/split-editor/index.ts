import SplitEditor from './split-editor.svelte';

export { SplitEditor };
export {
  autoFillIndex,
  draftFromSplit,
  isBalanced,
  makeSplitDraft,
  parseAmount,
  sameSplitDrafts,
  splitBalance,
  splitErrorField,
  splitErrors,
  splitQuantityInvalid,
  splitToInput,
  type SplitDraft
} from './split-draft';
