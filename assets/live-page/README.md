# Live-page libraries

Herdr embeds these scripts in the Windows executable and serves them from
the live page's own origin. Build and runtime do not need npm or a CDN.

- `/assets/chart-4.5.1.umd.min.js`: classic script; exposes `Chart`.
- `/assets/beautiful-mermaid-1.1.3.mjs`: ES module; exports
  `renderMermaidSVG(source, options)` and the other beautiful-mermaid APIs.

Use root-relative URLs with no query string. Chart.js is the upstream UMD
file, including its bundled @kurkle/color. beautiful-mermaid is bundled
with entities and elkjs into one browser module; it needs no imports from
outside that module. The release license and source notices are collected
in `THIRD-PARTY-NOTICES`.

## Regenerate

From this directory, with npm and Bun 1.4.2:

```sh
npm ci --ignore-scripts --no-audit --no-fund
bun bundle.mjs
```

For an upgrade, update the exact package versions and lockfile, then
replace the generated assets and update their paths in
`src/browser/live_protocol.rs`, the installed mod guide and the live-page
fixtures and consumers. Update `licenses/inventory.json` and the upstream
license copies, then run `just notices` from the repository root. Verify
both libraries in WebView2 with the same restrictive policy. Do not add a
CDN fallback.
