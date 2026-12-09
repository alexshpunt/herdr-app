import { test, expect } from 'bun:test';
import { auditTypography, checkTypography } from './lint-typography.mjs';

const scan = (file, source) => auditTypography(new Map([[file, source]]));
const rules = findings => findings.map(({ rule }) => rule).sort();
const all = ['font-family', 'font-size', 'font-weight', 'line-height'];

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
    '   div().w(px(90.)).text_size(lookup("chrome.title").size);',
    '   div().inline_code_style(user_style);',
    '}',
    '#[cfg(test)] mod tests { fn fixture() { div().font_semibold(); } }',
  ].join('\n'));
  expect(rules(findings)).toEqual(all);
  expect(findings.map(({ line }) => line)).toEqual([5, 5, 5, 5]);
});

test('native aliases follow conditional outputs and forward constants without consuming layout thresholds', () => {
  const findings = scan('src/fake.rs', [
    'fn paint() {',
    '    let size = if narrow { SMALL } else { 16. };',
    '    let leading = if width > px(90.) { role.leading } else { compact.leading };',
    '    div().text_size(px(size)).line_height(leading);',
    '}',
    'const SMALL: f32 = 12.;',
  ].join('\n'));
  expect(rules(findings)).toEqual(['font-size']);
  expect(findings[0].line).toBe(4);
  expect(findings[0].evidence).toBe('12.');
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
  const findings = scan('defaults/fake/main.js', [
    'const type = typography("settings.label");',
    'div().w(uiSize(90)).h(16).font_family(value).text_size(type.sizeDip).font_weight(type.weight).line_height(type.lineHeight);',
    'const css = "div {font-family: system-ui, sans-serif; font-size: var(--app-font); line-height: inherit; margin: 15px;}";',
    'const label = { fontFamily: type.family, fontWeight: type.weight, fontSize: type.sizeDip, lineHeight: type.lineHeight };',
  ].join('\n'));
  expect(findings).toEqual([]);
});

test('production owners have no local typography literals or grandfathered debt', () => {
  expect(checkTypography()).toEqual([]);
}, 15_000);
