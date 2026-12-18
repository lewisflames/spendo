import prettier from 'eslint-config-prettier';
import path from 'node:path';
import js from '@eslint/js';
import svelte from 'eslint-plugin-svelte';
import { defineConfig, includeIgnoreFile } from 'eslint/config';
import globals from 'globals';
import ts from 'typescript-eslint';
import noNativeTitle from './eslint-rules/no-native-title.js';

const gitignorePath = path.resolve(import.meta.dirname, '.gitignore');

// AGENTS.md "Architecture". Flat config replaces a rule's options instead of
// merging them, so an override restates every restriction it keeps.
const BACKEND_ONLY_THROUGH_TAURI_TS = [
  {
    name: '@tauri-apps/api/core',
    importNames: ['invoke'],
    message: 'Backend calls go through $lib/tauri.ts.'
  },
  {
    name: '@tauri-apps/api',
    importNames: ['core'],
    message: 'Backend calls go through $lib/tauri.ts; import isTauri from @tauri-apps/api/core.'
  }
];
const BINDINGS_ONLY_IN_TAURI_TS = {
  group: ['**/bindings', '**/bindings.js', '**/bindings.ts'],
  message: 'Import commands and types from $lib/tauri.ts, which wraps the generated bindings.'
};
const NO_REFRESH_AFTER_WRITES = {
  group: ['**/stores/db.svelte', '**/stores/db.svelte.js', '**/stores/db.svelte.ts'],
  importNames: ['refreshSession'],
  message:
    'Writes refresh the session through book-mutated events (book-mutations.ts); never call refreshSession() after a mutation.'
};
const NO_LUCIDE_BARREL = [
  {
    name: '@lucide/svelte',
    message: 'Import icons directly from @lucide/svelte/icons/<kebab-name>.'
  },
  {
    name: '@lucide/svelte/icons',
    message: 'Import icons directly from @lucide/svelte/icons/<kebab-name>.'
  }
];
const restrictedImports = (...patterns) => [
  'error',
  { paths: [...BACKEND_ONLY_THROUGH_TAURI_TS, ...NO_LUCIDE_BARREL], patterns }
];

export default defineConfig(
  includeIgnoreFile(gitignorePath),
  // The landing page is its own package (site/package.json) with its own check.
  { ignores: ['site/', 'src/lib/bindings.ts'] },
  js.configs.recommended,
  ts.configs.recommended,
  svelte.configs.recommended,
  prettier,
  svelte.configs.prettier,
  {
    languageOptions: { globals: { ...globals.browser } },
    rules: {
      'no-undef': 'off'
    }
  },
  {
    files: ['scripts/**', 'e2e/**', '*.config.*'],
    languageOptions: { globals: { ...globals.node } }
  },
  {
    files: ['src/**/*.ts', '**/*.svelte', '**/*.svelte.ts', '**/*.svelte.js'],
    languageOptions: {
      parserOptions: {
        projectService: true,
        extraFileExtensions: ['.svelte'],
        parser: ts.parser
      }
    },
    rules: {
      '@typescript-eslint/await-thenable': 'error',
      '@typescript-eslint/no-floating-promises': 'error'
    }
  },
  {
    rules: {
      'svelte/no-navigation-without-resolve': 'error',
      '@typescript-eslint/no-unused-vars': ['error', { argsIgnorePattern: '^_' }]
    }
  },
  {
    plugins: { spendo: { rules: { 'no-native-title': noNativeTitle } } },
    rules: {
      'no-restricted-imports': restrictedImports(BINDINGS_ONLY_IN_TAURI_TS, NO_REFRESH_AFTER_WRITES)
    }
  },
  {
    // The one module that may call the backend directly.
    files: ['src/lib/tauri.ts'],
    rules: {
      'no-restricted-imports': [
        'error',
        { paths: NO_LUCIDE_BARREL, patterns: [NO_REFRESH_AFTER_WRITES] }
      ]
    }
  },
  {
    files: ['src/lib/features/book/book-mutations.ts'],
    rules: { 'no-restricted-imports': restrictedImports(BINDINGS_ONLY_IN_TAURI_TS) }
  },
  {
    // Hints use the tooltip attachment.
    files: ['**/*.svelte'],
    rules: { 'spendo/no-native-title': 'error' }
  },
  {
    // Generic pass-through component: callers supply concrete hrefs.
    files: ['src/lib/components/ui/button/button.svelte'],
    rules: {
      'svelte/no-navigation-without-resolve': 'off'
    }
  }
);
