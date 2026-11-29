import boundaries from '@boundaries/eslint-plugin'
import js from '@eslint/js'
import { defineConfig, globalIgnores } from 'eslint/config'
import reactHooks from 'eslint-plugin-react-hooks'
import globals from 'globals'
import tseslint from 'typescript-eslint'

const NETWORK_MESSAGE = 'Only src/shared/api may touch the network (FR-FE-CLI-1).'

export default defineConfig([
  // Generated types are verified by the Rust drift check; public/ and scripts/ are plain JS.
  globalIgnores(['dist', 'coverage', 'src/shared/api/contracts']),
  {
    files: ['**/*.{ts,tsx,js,mjs}'],
    extends: [js.configs.recommended],
    languageOptions: { ecmaVersion: 2023, globals: { ...globals.browser } },
  },
  {
    files: ['**/*.{ts,tsx}'],
    extends: [tseslint.configs.recommendedTypeChecked, reactHooks.configs.flat.recommended],
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
  },
  {
    files: [
      'vite.config.ts',
      'eslint.config.js',
      'playwright.config.mjs',
      'scripts/**/*.mjs',
      'e2e/**/*.mjs',
    ],
    languageOptions: { globals: { ...globals.node } },
  },
  {
    // public/boot.js ships as written: a classic script that targets ES2017.
    files: ['public/**/*.js'],
    languageOptions: { ecmaVersion: 2017, sourceType: 'script' },
    rules: { 'no-unused-vars': ['error', { caughtErrors: 'none' }] },
  },
  {
    files: ['src/**/*.{ts,tsx}'],
    ignores: ['src/shared/api/**'],
    rules: {
      'no-restricted-globals': [
        'error',
        { name: 'fetch', message: NETWORK_MESSAGE },
        { name: 'WebSocket', message: NETWORK_MESSAGE },
      ],
      'no-restricted-properties': [
        'error',
        ...['window', 'globalThis', 'self'].flatMap((object) =>
          ['fetch', 'WebSocket'].map((property) => ({
            object,
            property,
            message: NETWORK_MESSAGE,
          })),
        ),
      ],
    },
  },
  {
    files: ['src/**/*.{ts,tsx}'],
    plugins: { boundaries },
    settings: {
      'import/resolver': {
        typescript: { alwaysTryTypes: true, project: './tsconfig.app.json' },
      },
      'boundaries/include': ['src/**/*'],
      // Test files may use the shared test helpers; production code may not.
      'boundaries/files': [{ pattern: '**/*.test.{ts,tsx}', category: 'test' }],
      'boundaries/elements': [
        { type: 'app', pattern: 'src/app' },
        { type: 'feature', pattern: 'src/features/*', capture: ['name'] },
        { type: 'shared-api', pattern: 'src/shared/api' },
        { type: 'shared-ui', pattern: 'src/shared/ui' },
        { type: 'shared-lib', pattern: 'src/shared/lib' },
        { type: 'shared-i18n', pattern: 'src/shared/i18n' },
        { type: 'shared-testing', pattern: 'src/shared/testing' },
      ],
    },
    rules: {
      'boundaries/no-unknown-files': 2,
      'boundaries/no-unknown-dependencies': 2,
      'boundaries/dependencies': [
        2,
        {
          default: 'disallow',
          // Without this, external packages are never evaluated.
          checkAllOrigins: true,
          policies: [
            // Third-party and Node packages are open by default.
            { allow: { to: { module: { origin: ['external', 'core'] } } } },
            // app -> app, features, shared
            {
              from: { element: { type: 'app' } },
              allow: {
                to: [
                  { element: { type: 'app' } },
                  { element: { type: 'feature' } },
                  { element: { type: ['shared-api', 'shared-ui', 'shared-lib', 'shared-i18n'] } },
                ],
              },
            },
            // feature -> itself (never another feature), shared
            {
              from: { element: { type: 'feature' } },
              allow: {
                to: [
                  {
                    element: {
                      type: 'feature',
                      captured: { name: '{{from.element.captured.name}}' },
                    },
                  },
                  { element: { type: ['shared-api', 'shared-ui', 'shared-lib', 'shared-i18n'] } },
                ],
              },
            },
            // shared/ui -> shared/ui, shared/lib
            {
              from: { element: { type: 'shared-ui' } },
              allow: { to: { element: { type: ['shared-ui', 'shared-lib'] } } },
            },
            // Test files -> shared test helpers
            {
              from: { file: { categories: 'test' } },
              allow: { to: { element: { type: 'shared-testing' } } },
            },
            // The other shared folders import only themselves.
            {
              from: { element: { type: 'shared-lib' } },
              allow: { to: { element: { type: 'shared-lib' } } },
            },
            {
              from: { element: { type: 'shared-api' } },
              allow: { to: { element: { type: 'shared-api' } } },
            },
            {
              from: { element: { type: 'shared-i18n' } },
              allow: { to: { element: { type: 'shared-i18n' } } },
            },
            {
              from: { element: { type: 'shared-testing' } },
              allow: { to: { element: { type: 'shared-testing' } } },
            },
          ],
        },
      ],
    },
  },
])
