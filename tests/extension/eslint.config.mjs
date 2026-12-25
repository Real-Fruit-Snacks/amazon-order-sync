// ESLint for the extension, the dashboard, the website, the tests and the tools. From the
// repository root, after npm ci --prefix tests/extension:
//   npx --prefix tests/extension eslint -c tests/extension/eslint.config.mjs browser-extension server docs tools tests
import js from '@eslint/js';
import globals from 'globals';

export default [
  // rfs-motion.js is a copy from the shared design system.
  { ignores: ['**/node_modules/', '**/rfs-motion.js'] },
  js.configs.recommended,
  {
    // An empty catch, or one that ignores its error, is how this code says "carry on without it".
    rules: { 'no-empty': ['error', { allowEmptyCatch: true }], 'no-unused-vars': ['error', { caughtErrors: 'none' }] },
  },
  {
    files: ['browser-extension/*.js'],
    languageOptions: { sourceType: 'script', globals: { ...globals.browser, ...globals.webextensions } },
  },
  {
    files: ['server/*.js', 'docs/*.js'],
    languageOptions: { sourceType: 'script', globals: globals.browser },
  },
  {
    files: ['tests/**/*.js', '**/*.mjs'],
    languageOptions: { sourceType: 'module', globals: globals.node },
  },
];
