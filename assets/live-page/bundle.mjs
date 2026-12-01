// Regenerate the Windows live-page assets. No browser build runs at app build time.
const dir = import.meta.dir;
const chart = Bun.file(`${dir}/node_modules/chart.js/dist/chart.umd.min.js`);
const attribution = await Bun.file(`${dir}/../../licenses/elkjs-attribution.txt`).text();
const diagram = await Bun.build({
  entrypoints: [`${dir}/node_modules/beautiful-mermaid/dist/index.js`],
  target: "browser",
  format: "esm",
  minify: true,
  banner: `/*!\n${attribution.trim()}\n*/`,
});
if (!diagram.success || diagram.outputs.length !== 1) {
  throw new Error("Expected one standalone beautiful-mermaid module");
}
await Bun.write(`${dir}/chart-4.5.1.umd.min.js`, chart);
await Bun.write(`${dir}/beautiful-mermaid-1.1.3.mjs`, diagram.outputs[0]);
