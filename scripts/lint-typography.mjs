import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { isModSource, scanCssDeclarations, scanTypography } from './typography-scan.mjs';
import { scanRust } from './typography-rust.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const baselinePath = 'scripts/typography-baseline.json';
const roots = [
  'defaults', 'src', 'crates/herdr-shell/src',
  'vendor/gpui-kit/crates/base/src', 'vendor/gpui-kit/crates/fps/src',
];
// Central definitions, not consumer exemptions. GPUI platform font metrics
// and the vendored Ghostty terminal engine are upstream infrastructure;
// App-owned terminal/Markdown/ANSI style bindings are scanned above.
const definitions = new Set([
  'src/settings.rs', 'src/settings/fonts.rs', 'src/ui_scale.rs', 'src/ui_scale/typography.rs',
  'crates/herdr-shell/src/runtime/diagnostic_type.rs',
  'vendor/gpui-kit/crates/base/src/theme_tokens.rs',
  'vendor/gpui-kit/crates/fps/src/typography.rs',
]);
const guidance = {
  'font-family': 'Inherit the configured face or use the family from an appropriate role.',
  'font-size': 'Use the pre-zoom DIP size from an appropriate role.',
  'font-weight': 'Use the role weight or a shared semantic weight.',
  'line-height': 'Use the role leading in the units the renderer expects.',
  font: 'Use role fields instead of a fixed CSS font shorthand.',
};

function collect(dir, sources) {
  for (const entry of readdirSync(join(root, dir), { withFileTypes: true })) {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory()) {
      if (!['node_modules', 'tests', 'fixtures'].includes(entry.name)) collect(path, sources);
    } else if (entry.isFile() && !definitions.has(path) && !/(?:\/tests|_tests|\.test|\.spec)\.[^.]+$/.test(path)) {
      if (isModSource(path) || /\.(rs|css|html)$/.test(path)) sources.set(path, readFileSync(join(root, path), 'utf8'));
    }
  }
}

// Inline browser code does not establish a second line box in the paragraph.
function isLineBoxMechanic(finding, sources) {
  if (finding.file !== 'src/browser/live_theme.js' || finding.site !== 'line-height: 0') return false;
  const line = sources.get(finding.file).split('\n')[finding.line - 1];
  return /^\s*:where\(code, kbd, samp\) \{ \$\{face\(theme\.inlineCode, mono\)\} line-height: 0; \}$/.test(line);
}

// Public legacy DSL helpers are forwarded unchanged, not chosen as a style by
// the bridge. No other sites in the bridge are exempt from the guard.
function isWeightAdapter(finding, sources) {
  if (finding.file !== 'crates/herdr-shell/src/style.rs' || finding.rule !== 'font-weight') return false;
  const line = sources.get(finding.file).split('\n')[finding.line - 1];
  return /^\s*\("(font_(?:thin|extralight|light|normal|medium|semibold|bold|extrabold|black))", \|style\| style\.\1\(\)\),$/.test(line);
}

export function auditTypography(sources) {
  const javascript = new Map([...sources].filter(([file]) => isModSource(file)));
  const findings = scanTypography(javascript);
  for (const [file, source] of sources) {
    if (file.endsWith('.rs')) findings.push(...scanRust(file, source));
    if (/\.(css|html)$/.test(file)) {
      for (const { index, rule, site } of scanCssDeclarations(source)) {
        findings.push({ file, rule, site, line: source.slice(0, index).split('\n').length });
      }
    }
  }
  return findings.filter(finding => !isLineBoxMechanic(finding, sources) && !isWeightAdapter(finding, sources))
    .sort((a, b) => a.file.localeCompare(b.file) || a.line - b.line || (a.column ?? 0) - (b.column ?? 0));
}

export function checkTypography() {
  const baseline = JSON.parse(readFileSync(join(root, baselinePath), 'utf8'));
  if (!Array.isArray(baseline) || baseline.length !== 0) throw new Error(`${baselinePath} must stay empty.`);
  const sources = new Map();
  for (const path of roots) collect(path, sources);
  return auditTypography(sources);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const findings = checkTypography();
  for (const { file, line, column, rule, site, evidence } of findings) {
    console.error(`${file}:${line}${column ? `:${column}` : ''} [${rule}] ${guidance[rule]}\n  ${site}${evidence ? ` (${evidence})` : ''}\n  Define missing App roles in src/ui_scale/typography.rs or native Kit tokens in vendor/gpui-kit/crates/base/src/theme_tokens.rs.`);
  }
  if (findings.length) process.exitCode = 1;
  else console.log('Typography lint passed (empty baseline).');
}
