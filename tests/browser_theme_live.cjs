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
  const [script, font, mono] = await Promise.all([
    readFile(join(__dirname, '../src/browser/live_theme.js'), 'utf8'),
    readFile(join(__dirname, '../assets/fonts/Geist.ttf')),
    readFile(join(__dirname, '../assets/fonts/JetBrainsMono-Variable.ttf')),
  ]);
  const bundledFaces = { Geist: 'geist', 'JetBrains Mono': 'jetbrains-mono' };
  const role = (family, sizeDip, weight, lineHeight) => ({ family, sizeDip, weight, lineHeight });
  const paper = {
    dark: false, zoom: 1, bundledFaces, faceWeightRange: '100 900',
    body: role('Geist', 13, 400, 1.5),
    h1: role('Geist', 18, 600, 1.5),
    h2: role('Geist', 16, 600, 1.5),
    h3: role('Geist', 13, 600, 1.5),
    inlineCode: role('JetBrains Mono', 14, 400, null),
    blockCode: role('JetBrains Mono', 14, 400, 1.25),
    strongWeight: 700, background: '#faf8f3', foreground: '#173044',
    raised: '#ece9e1', input: '#ababab', ring: '#254467', accent: '#2858ae', dim: '#909090',
  };
  const ink = {
    ...paper, dark: true, zoom: 1.25,
    body: role('Arial', 16, 400, 1.5), h1: role('Arial', 20, 600, 1.5),
    inlineCode: role('Consolas', 16, 400, null),
    blockCode: role('Consolas', 16, 400, 1.5), background: '#18191c', foreground: '#e5e5e5', raised: '#25262a',
  };
  const page = `<!doctype html><meta charset="utf-8"><title>Live theme test</title>
<script>${script.trim()}(${JSON.stringify(paper)});</script>
<style>
@layer fixture { :where(#layered) { background: rgb(1, 2, 3); border-radius: 0; } }
:where(#authored) { color: rgb(22, 33, 44); font-family: monospace; font-size: 15px; line-height: 19px; }
</style>
<h1>Plain HTML</h1><a href="#link">Link</a>
<p id="prose">Body <strong>strong</strong> <code id="inline">literal</code></p>
<p><strong><code id="strong-code">bold code</code></strong> <code><strong id="code-strong">bold inside code</strong></code>
<b><kbd id="bold-kbd">bold keyboard</kbd></b> <samp><b id="samp-bold">bold sample</b></samp></p>
<pre><code id="fence">block</code> <strong><code id="fence-strong-code">block nested</code></strong></pre>
<input aria-label="Text"><button id="default">Default</button>
<button id="layered">Authored layer</button><button id="authored">Authored CSS</button>
<output id="result">pending</output>
<script>
(async () => {
  const css = selector => getComputedStyle(document.querySelector(selector));
  const type = selector => {
    const {fontFamily, fontSize, fontWeight, lineHeight} = css(selector);
    return [fontFamily, fontSize, fontWeight, lineHeight];
  };
  const snapshot = () => ({
    background: css('html').backgroundColor, foreground: css('h1').color,
    scheme: css('html').colorScheme,
    heading: type('h1'), prose: type('#prose'), strong: type('strong'),
    inline: type('#inline'), fence: type('#fence'),
    strongCode: type('#strong-code'), codeStrong: type('#code-strong'),
    boldKbd: type('#bold-kbd'), sampBold: type('#samp-bold'), fenceStrongCode: type('#fence-strong-code'),
    buttonFont: css('#default').fontFamily, button: css('#default').backgroundColor,
    inputBorder: css('input').borderTopColor, link: css('a').color,
    layered: css('#layered').backgroundColor, authored: type('#authored'),
    styles: document.querySelectorAll('style[data-herdr-live-theme]').length,
  });
  const before = snapshot();
  const fontLoaded = (await Promise.all([
    document.fonts.load('16px "Herdr Live geist"'),
    document.fonts.load('16px "Herdr Live jetbrains-mono"'),
  ])).every(faces => faces.length === 1 && faces[0].status === 'loaded');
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
    } else if (request.url === '/assets/jetbrains-mono.ttf') {
      response.writeHead(200, { 'Content-Type': 'font/ttf', 'X-Content-Type-Options': 'nosniff' }).end(mono);
    } else {
      response.writeHead(404).end();
    }
  });
  try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const { stdout, stderr } = await run(browser, [
      '--headless', '--disable-gpu', '--no-first-run', '--disable-background-networking', '--no-proxy-server',
      `--user-data-dir=${profile}`, '--dump-dom', `http://127.0.0.1:${server.address().port}/`, ...flags,
    ], { timeout: 20000 });
    const result = /<output id="result">([^<]*)<\/output>/.exec(stdout)?.[1];
    assert(result && result !== 'pending', `Browser did not report computed styles:\n${stdout.slice(0, 1000)}\n${stderr.slice(-1500)}`);
    const { before, after, fontLoaded } = JSON.parse(result);
    assert(fontLoaded, 'The same-origin embedded fonts loaded');
    assert.deepEqual(before, {
      background: 'rgb(250, 248, 243)', foreground: 'rgb(23, 48, 68)', scheme: 'light',
      heading: ['"Herdr Live geist", system-ui, sans-serif', '18px', '600', '27px'],
      prose: ['"Herdr Live geist", system-ui, sans-serif', '13px', '400', '19.5px'],
      strong: ['"Herdr Live geist", system-ui, sans-serif', '13px', '700', '19.5px'],
      inline: ['"Herdr Live jetbrains-mono", monospace', '14px', '400', '0px'],
      fence: ['"Herdr Live jetbrains-mono", monospace', '14px', '400', '17.5px'],
      strongCode: ['"Herdr Live jetbrains-mono", monospace', '14px', '700', '0px'],
      codeStrong: ['"Herdr Live jetbrains-mono", monospace', '14px', '700', '0px'],
      boldKbd: ['"Herdr Live jetbrains-mono", monospace', '14px', '700', '0px'],
      sampBold: ['"Herdr Live jetbrains-mono", monospace', '14px', '700', '0px'],
      fenceStrongCode: ['"Herdr Live jetbrains-mono", monospace', '14px', '700', '17.5px'],
      buttonFont: '"Herdr Live geist", system-ui, sans-serif',
      button: 'rgb(236, 233, 225)', inputBorder: 'rgb(171, 171, 171)', link: 'rgb(40, 88, 174)',
      layered: 'rgb(1, 2, 3)', authored: ['monospace', '15px', '400', '19px'], styles: 1,
    });
    assert.deepEqual(after, {
      ...before, background: 'rgb(24, 25, 28)', foreground: 'rgb(229, 229, 229)', scheme: 'dark',
      heading: ['Arial, system-ui, sans-serif', '25px', '600', '37.5px'],
      prose: ['Arial, system-ui, sans-serif', '20px', '400', '30px'],
      strong: ['Arial, system-ui, sans-serif', '20px', '700', '30px'],
      inline: ['Consolas, monospace', '20px', '400', '0px'],
      fence: ['Consolas, monospace', '20px', '400', '30px'],
      strongCode: ['Consolas, monospace', '20px', '700', '0px'],
      codeStrong: ['Consolas, monospace', '20px', '700', '0px'],
      boldKbd: ['Consolas, monospace', '20px', '700', '0px'],
      sampBold: ['Consolas, monospace', '20px', '700', '0px'],
      fenceStrongCode: ['Consolas, monospace', '20px', '700', '30px'],
      buttonFont: 'Arial, system-ui, sans-serif',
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
