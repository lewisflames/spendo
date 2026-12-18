import {
  extensionOf,
  selectPendingAttachments,
  type PendingSelection
} from '$lib/features/transactions/attachment-utils';
import type { AttachmentInfo } from '$lib/tauri';

/**
 * Files a finished reconciliation keeps. The extension allowlist and the cap
 * mirror `STATEMENT_TYPES` and `MAX_STATEMENT_FILES` in
 * `src-tauri/src/statement_files.rs`; the backend re-validates every file.
 */
export const STATEMENT_FILE_EXTENSIONS = [
  'pdf',
  'csv',
  'txt',
  'tsv',
  'png',
  'jpg',
  'jpeg',
  'gif',
  'webp'
];

export const MAX_STATEMENT_FILES = 5;

const IMAGE_EXTENSIONS = ['png', 'jpg', 'jpeg', 'gif', 'webp'];

export function isStatementFile(path: string): boolean {
  return STATEMENT_FILE_EXTENSIONS.includes(extensionOf(path));
}

export function isImagePath(path: string): boolean {
  return IMAGE_EXTENSIONS.includes(extensionOf(path));
}

/**
 * Which picked or dropped paths join the files Finish will keep. Files a
 * reopened statement left waiting (`waiting`) come along anyway, so new ones
 * only fill the room they leave.
 */
export function selectStatementFiles(
  existing: string[],
  incoming: string[],
  waiting = 0
): PendingSelection {
  return selectPendingAttachments(
    existing,
    incoming,
    Math.max(MAX_STATEMENT_FILES - waiting, 0),
    STATEMENT_FILE_EXTENSIONS
  );
}

/** Room left on a finished statement for more files. */
export function statementFileRoom(files: AttachmentInfo[]): number {
  return Math.max(MAX_STATEMENT_FILES - files.length, 0);
}
