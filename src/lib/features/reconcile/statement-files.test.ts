import { describe, expect, it } from 'vitest';
import type { AttachmentInfo } from '$lib/tauri';
import {
  MAX_STATEMENT_FILES,
  isImagePath,
  isStatementFile,
  selectStatementFiles,
  statementFileRoom
} from './statement-files';

describe('isStatementFile', () => {
  it('accepts PDFs, statement CSVs and pictures', () => {
    for (const name of ['a.pdf', 'a.CSV', 'a.txt', 'a.tsv', 'a.png', 'a.JPEG', 'a.webp']) {
      expect(isStatementFile(`/home/me/${name}`)).toBe(true);
    }
  });

  it('refuses other files', () => {
    expect(isStatementFile('/home/me/a.docx')).toBe(false);
    expect(isStatementFile('/home/me/README')).toBe(false);
    expect(isStatementFile('/home/a.pdf/notes')).toBe(false);
  });
});

describe('isImagePath', () => {
  it('tells pictures from documents', () => {
    expect(isImagePath('/tmp/scan.png')).toBe(true);
    expect(isImagePath('/tmp/statement.csv')).toBe(false);
  });
});

describe('selectStatementFiles', () => {
  it('adds allowed new paths and reports the rest', () => {
    const out = selectStatementFiles(['/s/jan.csv'], ['/s/jan.csv', '/s/jan.pdf', '/s/notes.docx']);
    expect(out.added).toEqual(['/s/jan.pdf']);
    expect(out.unsupported).toEqual(['/s/notes.docx']);
    expect(out.overflow).toBe(0);
  });

  it('leaves room for files waiting from a reopened statement', () => {
    const incoming = ['/s/1.pdf', '/s/2.pdf', '/s/3.pdf'];
    const out = selectStatementFiles([], incoming, MAX_STATEMENT_FILES - 2);
    expect(out.added).toEqual(['/s/1.pdf', '/s/2.pdf']);
    expect(out.overflow).toBe(1);
    expect(selectStatementFiles([], incoming, MAX_STATEMENT_FILES + 1).added).toEqual([]);
  });
});

describe('statementFileRoom', () => {
  it('counts down from the cap and never goes below zero', () => {
    const file = (guid: string): AttachmentInfo => ({
      guid,
      filename: `${guid}.pdf`,
      mimeType: 'application/pdf',
      byteSize: 2,
      createdAt: '2025-01-05T00:00:00Z'
    });
    expect(statementFileRoom([])).toBe(MAX_STATEMENT_FILES);
    expect(statementFileRoom([file('a'), file('b')])).toBe(MAX_STATEMENT_FILES - 2);
    expect(statementFileRoom(Array.from({ length: 7 }, (_, i) => file(`f${i}`)))).toBe(0);
  });
});
