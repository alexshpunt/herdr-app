// Exercise the live-page CSS cascade and bundled font in a real browser.
// Usage: node tests/browser_theme_live.cjs CHROMIUM_EXECUTABLE [CHROMIUM_FLAGS...]
const assert = require('node:assert/strict');
const { execFile } = require('node:child_process');
const { once } = require('node:events');
const { mkdtemp, readFile, rm } = require('node:fs/promises');
const { createServer } = require('node:http');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { promisify } = require('node:util');

const run = promisify(execFile);

async function main() {
  const [browser, ...flags] = process.argv.slice(2);
  assert(browser, 'Pass the path to a Chromium browser');
  const [script, font] = await Promise.all([
    readFile(join(__dirname, '../src/browser/live_theme.js'), 'utf8'),
    readFile(join(__dirname, '../assets/fonts/Geist.ttf')),
  ]);
  const paper = {
    dark: false, font: 'Geist', background: '#faf8f3', foreground: '#173044',
    raised: '#ece9e1', input: '#ababab', ring: '#254467', accent: '#2858ae', dim: '#909090',
  };
  const ink = {
    ...paper, dark: true, font: 'Arial', background: '#18191c', foreground: '#e5e5e5', raised: '#25262a',
  };
  const page = `<!doctype html><meta charset="utf-8"><title>Live theme test</title>
<script>${script.trim()}(${JSON.stringify(paper)});</script>
<style>
@layer fixture { :where(#layered) { background: rgb(1, 2, 3); border-radius: 0; } }
:where(#authored) { color: rgb(22, 33, 44); font-family: monospace; }
</style>
<h1>Plain HTML</h1><a href="#link">Link</a>
<input aria-label="Text"><button id="default">Default</button>
<button id="layered">Authored layer</button><button id="authored">Authored CSS</button>
<output id="result">pending</output>
<script>
(async () => {
  const css = selector => getComputedStyle(document.querySelector(selector));
  const snapshot = () => ({
    background: css('html').backgroundColor, foreground: css('h1').color,
    scheme: css('html').colorScheme, headingFont: css('h1').fontFamily,
    buttonFont: css('#default').fontFamily, button: css('#default').backgroundColor,
    inputBorder: css('input').borderTopColor, link: css('a').color,
    layered: css('#layered').backgroundColor, authored: css('#authored').fontFamily,
    styles: document.querySelectorAll('style[data-herdr-live-theme]').length,
  });
  const before = snapshot();
  const faces = await document.fonts.load('16px "Herdr Live Geist"');
  const fontLoaded = faces.length === 1 && faces[0].status === 'loaded';
  ${script.trim()}(${JSON.stringify(ink)});
  document.querySelector('#result').textContent = JSON.stringify({ before, after: snapshot(), fontLoaded });
})().catch(error => { document.querySelector('#result').textContent = error.message; });
</script>`;
  const profile = await mkdtemp(join(tmpdir(), 'herdr-live-theme-'));
  const server = createServer((request, response) => {
    if (request.url === '/') {
      response.writeHead(200, {
        'Content-Type': 'text/html; charset=utf-8',
        'Content-Security-Policy': "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; font-src 'self'",
      }).end(page);
    } else if (request.url === '/assets/geist.ttf') {
      response.writeHead(200, { 'Content-Type': 'font/ttf', 'X-Content-Type-Options': 'nosniff' }).end(font);
    } else {
      response.writeHead(404).end();
    }
  });
  try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const { stdout } = await run(browser, [
      '--headless', '--disable-gpu', '--no-first-run', '--disable-background-networking',
      `--user-data-dir=${profile}`, '--dump-dom', `http://127.0.0.1:${server.address().port}/`, ...flags,
    ], { timeout: 20000 });
    const result = /<output id="result">([^<]*)<\/output>/.exec(stdout)?.[1];
    assert(result && result !== 'pending', `Browser did not report computed styles: ${result}`);
    const { before, after, fontLoaded } = JSON.parse(result);
    assert(fontLoaded, 'The same-origin embedded Geist font loaded');
    assert.deepEqual(before, {
      background: 'rgb(250, 248, 243)', foreground: 'rgb(23, 48, 68)', scheme: 'light',
      headingFont: '"Herdr Live Geist", system-ui, sans-serif',
      buttonFont: '"Herdr Live Geist", system-ui, sans-serif',
      button: 'rgb(236, 233, 225)', inputBorder: 'rgb(171, 171, 171)', link: 'rgb(40, 88, 174)',
      layered: 'rgb(1, 2, 3)', authored: 'monospace', styles: 1,
    });
    assert.deepEqual(after, {
      ...before, background: 'rgb(24, 25, 28)', foreground: 'rgb(229, 229, 229)', scheme: 'dark',
      headingFont: 'Arial, system-ui, sans-serif', buttonFont: 'Arial, system-ui, sans-serif',
      button: 'rgb(37, 38, 42)',
    });
    console.log('Live-page defaults, embedded font, authored CSS, and appearance update passed.');
  } finally {
    server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 5 });
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
