// Vite's ambient module types (`*.css`, `*.svg`, `import.meta.env`, …).
// TypeScript 6 enables `noUncheckedSideEffectImports` by default, so without
// this the CSS side-effect imports in main.tsx fail with TS2882.
/// <reference types="vite/client" />
