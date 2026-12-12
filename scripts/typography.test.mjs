import { test, expect } from 'bun:test';
import { readFileSync } from 'node:fs';
import { auditTypography, checkTypography } from './lint-typography.mjs';

const scan = (file, source) => auditTypography(new Map([[file, source]]));
const rules = findings => findings.map(({ rule }) => rule).sort();
const all = ['font-family', 'font-size', 'font-weight', 'line-height'];

test('host-value suppression requires a trailing reason', () => {
  const findings = scan('defaults/fake/main.js', [
    'div().text_size(host.size); // typography-guard: host-value measured by host',
    'div().text_size(other.size); // typography-guard: host-value',
    'div().text_size(third.size); // typography-guard: host-value   ',
    'div().text_size("// typography-guard: host-value not a comment");',
  ].join('\n'));
  expect(findings.map(({ line }) => line)).toEqual([2, 3, 4]);
});

test('mod styles reject locally aliased faces, rem sizes, fixed weights and literal leading', () => {
  const findings = scan('defaults/fake/main.js', [
    'const F = "Arial", BASE = 15, LH = 1.3;',
    'ui.font_family(F).text_size(uiSize(BASE)).font_semibold().line_height(LH);',
  ].join('\n'));
  expect(rules(findings)).toEqual(all);
  expect(findings.map(({ line }) => line)).toEqual([2, 2, 2, 2]);
  expect(findings[0].evidence).toBe('"Arial"');
});

test('native styles reject direct literals and scoped aliases, but not measurements', () => {
  const findings = scan('src/fake.rs', [
    'const FACE: &str = "Arial";',
    'fn paint() {',
    '   let local = px(15.);',
    '   let lh = relative(1.3);',
    '   div().font_family(FACE).text_size(local).font_weight(FontWeight::SEMIBOLD).line_height(lh);',
    '   div().w(px(90.)).text_size(px(crate::theme_tokens::BODY_SIZE));',
    '   div().inline_code_style(user_style);',
    '}',
    '#[cfg(test)] mod tests { fn fixture() { div().font_semibold(); } }',
    'use gpui::{px, relative};',
  ].join('\n'));
  expect(rules(findings)).toEqual(all);
  expect(findings.map(({ line }) => line)).toEqual([5, 5, 5, 5]);
});

test('native aliases follow conditional outputs and forward constants without consuming layout thresholds', () => {
  const findings = scan('src/fake.rs', [
    'fn paint() {',
    '    let size = if narrow { SMALL } else { 16. };',
    '    let leading = if width > px(90.) { cx.theme().tokens.typography.body.line_height } else { cx.theme().tokens.typography.compact.line_height };',
    '    div().text_size(px(size)).line_height(leading);',
    '}',
    'const SMALL: f32 = 12.;',
    'use gpui::px;',
  ].join('\n'));
  expect(rules(findings)).toEqual(['font-size']);
  expect(findings[0].line).toBe(4);
  expect(findings[0].evidence).toBe('12.');
});

test('typography sinks reject nested helper literals and imported or unresolved constants', () => {
  const files = new Map([
    ['defaults/fake/values.js', 'export const SIZE = 14;'],
    ['defaults/fake/main.js', [
      "import { SIZE } from './values.js'; import { typography } from 'herdr';",
      'div().text_size(Math.max(14, 12));',
      'div().text_size(SIZE);',
      'div().text_size(UNRESOLVED);',
      'div().font_family(selectFace("Arial"));',
      'div().text_size(typography("settings.label").sizeDip);',
    ].join('\n')],
  ]);
  const findings = auditTypography(files);
  expect(findings.map(({ line, rule }) => [line, rule])).toEqual([
    [2, 'font-size'], [3, 'font-size'], [4, 'font-size'], [5, 'font-family'],
  ]);
});

test('mod helpers cannot hide literals or spoof central role imports', () => {
  const findings = scan('defaults/fake/main.js', [
    'function render(size) { return div().text_size(size); }',
    'render(14);',
    'const typography = () => 14;',
    'div().text_size(typography("label"));',
    'import { uiText } from "./values.js";',
    'div().text_size(uiText.body);',
    'const choices = { size: 15 }; div().text_size(choices.size);',
  ].join('\n'));
  expect(findings.map(({ line }) => line)).toEqual([1, 4, 6, 7]);
});

test('unproven member values and spoofed conversion wrappers fail closed', () => {
  const native = scan('src/fake.rs', 'fn paint() { div().text_size(untrusted.value); div().line_height(role.leading); }');
  expect(native.map(({ rule }) => rule)).toEqual(['font-size', 'line-height']);
  const mod = scan('defaults/fake/main.js', [
    'import { typography } from "herdr";',
    'function px() { return 14; }',
    'div().text_size(px()); div().text_size(px(typography("label").sizeDip));',
  ].join('\n'));
  expect(mod.map(({ rule }) => rule)).toEqual(['font-size', 'font-size']);
});

test('imported conversion wrappers must wrap a proven role', () => {
  const findings = scan('defaults/fake/main.js', [
    'import { typography, px } from "herdr";',
    'div().text_size(px(typography("label").sizeDip));',
    'div().text_size(px());',
  ].join('\n'));
  expect(findings.map(({ line }) => line)).toEqual([3]);
});

test('unhandled JavaScript expression kinds fail closed at style sinks', () => {
  const findings = scan('defaults/fake/main.js', [
    'div().text_size(14 | 0);',
    'div().text_size(~~14);',
    'div().text_size(void unknownValue);',
  ].join('\n'));
  expect(findings.map(({ line, rule }) => [line, rule])).toEqual([
    [1, 'font-size'], [2, 'font-size'], [3, 'font-size'],
  ]);
});

test('nullable role projections ignore only the null branch', () => {
  const findings = scan('defaults/fake/main.js', [
    'import { typography } from "herdr";',
    'const role = choice ? typography("code.block") : null;',
    'div().text_size(role.sizeDip);',
    'const bad = choice ? { sizeDip: 14 } : null;',
    'div().text_size(bad.sizeDip);',
  ].join('\n'));
  expect(findings.map(({ line }) => line)).toEqual([5]);
});

test('object styles and CSS substitutions reject unproven typography', () => {
  const findings = scan('defaults/fake/main.js', [
    'import { SIZE } from "./values.js";',
    'const style = { fontSize: SIZE };',
    'element.font_size = other.size;',
    'const css = `body { font-size: ${SIZE}px; }`;',
  ].join('\n'));
  expect(findings.map(({ line }) => line)).toEqual([2, 3, 4]);
});

test('native typography sinks reject helper literals and imported or unresolved constants', () => {
  const findings = scan('src/fake.rs', [
    'use crate::values::SIZE;',
    'fn paint() {',
    '    div().text_size(Pixels::from(14.0));',
    '    div().text_size(calculate_size(14.0));',
    '    div().text_size(SIZE);',
    '    div().text_size(UNKNOWN);',
    '    div().text_size(lookup("chrome.title").size);',
    '    div().text_size(arbitrary());',
    '    div().text_size(crate::values::SIZE);',
    '}',
  ].join('\n'));
  expect(findings.map(({ line, rule }) => [line, rule])).toEqual([
    [3, 'font-size'], [4, 'font-size'], [5, 'font-size'], [6, 'font-size'],
    [7, 'font-size'], [8, 'font-size'], [9, 'font-size'],
  ]);
});

test('table renderer follows its sole caller rather than trusting its size parameter', () => {
  const file = 'vendor/gpui-kit/crates/base/src/text/node.rs';
  const source = [
    'fn render_table(x: X, text_size: Pixels) { div().text_size(text_size); }',
    'fn render() { let size = px(14.); Self::render_table(x, size); }',
    'use gpui::px;',
  ].join('\n');
  const findings = scan(file, source);
  expect(findings.map(({ evidence }) => evidence)).toEqual(['14.']);
  expect(scan(file, source.replace('px(14.)', 'px(crate::theme_tokens::TABLE_SIZE)'))).toEqual([]);
});

test('heading provenance fails closed when central helper bodies change', () => {
  const file = 'vendor/gpui-kit/crates/base/src/text/node.rs';
  const source = readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  const checkMutation = (before, after, site) => {
    expect(source).toContain(before);
    const findings = scan(file, source.replace(before, after));
    expect(findings.some(finding => finding.site === site)).toBe(true);
  };
  checkMutation('crate::theme_tokens::UNIFIED_HEADING_SCALES[index]', '1.2', 'text_size(text_size)');
  checkMutation('crate::theme_tokens::LEGACY_HEADING_METRICS[index]', '(1.0, 1.3, 1.4)', 'line_height(relative(line_height))');
});

test('authored CSS is checked in files, browser templates, style attributes and Rust strings', () => {
  const css = 'font-family: "Arial", sans-serif; font-size: 15px; font-weight: 500; line-height: 1.4;';
  expect(rules(scan('src/owned.css', '.a { ' + css + ' }'))).toEqual(all);
  expect(rules(scan('src/browser/fake.js', 'const SIZE = 15; const style = ' +
    String.fromCharCode(96) + '.a { ' + css.replace('15px', '${SIZE}px') + ' }' + String.fromCharCode(96)))).toEqual(all);
  expect(rules(scan('src/owned.html', "<span style='" + css + "'>text</span>"))).toEqual(all);
  expect(rules(scan('src/owned.rs', 'static PAGE: &str = r#"<span style=' +
    "'" + css + "'>text</span>\"#;"))).toEqual(all);
});

test('dynamic font samples, typography tokens and unrelated layout dimensions are allowed', () => {
  const findings = scan('defaults/frame/settings/main.js', [
    'import { typography } from "herdr";',
    'const type = typography("settings.label");',
    'class Settings { fontButton(family) { div().w(uiSize(90)).h(16).font_family(family).text_size(type.sizeDip).font_weight(type.weight).line_height(type.lineHeight); } }',
    'const css = "div {font-family: system-ui, sans-serif; font-size: var(--app-font); line-height: inherit; margin: 15px;}";',
    'const label = { fontFamily: type.family, fontWeight: type.weight, fontSize: type.sizeDip, lineHeight: type.lineHeight };',
  ].join('\n'));
  expect(findings).toEqual([]);
});

test('production owners have no local typography literals or grandfathered debt', () => {
  expect(checkTypography()).toEqual([]);
}, 15_000);

// Deliberate failure for the CI gate verification branch; never merge.
test('CI gate verification deliberately fails', () => { expect(false).toBe(true); });
