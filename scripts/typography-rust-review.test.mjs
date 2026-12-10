import { test, expect } from 'bun:test';
import { readFileSync } from 'node:fs';
import { scanRust } from './typography-rust.mjs';

const scan = source => scanRust('src/guard-probe.rs', source);

test('mutable typography aliases fail closed even when their initializer is a central token', () => {
  const findings = scan([
    'fn paint() {',
    ' let mut size = crate::theme_tokens::BODY_SIZE;',
    ' size = gpui::px(14.);',
    ' div().text_size(size);',
    ' let alias = size;',
    ' let _ = Style { font_size: alias };',
    '}',
  ].join('\n'));
  expect(findings.map(f => [f.line, f.rule])).toEqual([[4, 'font-size'], [6, 'font-size']]);
});

test('shadowing keeps the closest binding, including an uninitialized local', () => {
  const findings = scan([
    'fn paint() {',
    ' let size = crate::theme_tokens::BODY_SIZE;',
    ' div().text_size(size);',
    ' { let mut size = crate::theme_tokens::BODY_SIZE; size = gpui::px(14.); div().text_size(size); }',
    ' { let size; size = gpui::px(14.); div().text_size(size); }',
    ' div().text_size(size);',
    ' { let mut size = gpui::px(14.); let size = crate::theme_tokens::BODY_SIZE; div().text_size(size); }',
    '}',
  ].join('\n'));
  expect(findings.map(f => [f.line, f.rule])).toEqual([[4, 'font-size'], [5, 'font-size']]);
});

test('style struct initializers fail closed on imported constants and helper calls', () => {
  const findings = scan([
    'use crate::values::SIZE;',
    'fn paint() {',
    ' let a = TextStyleRefinement { font_size: Some(SIZE), ..Default::default() };',
    ' let b = TextStyleRefinement { font_size: calculate_size(14.), ..Default::default() };',
    ' let good = TextStyleRefinement { font_size: Some(crate::theme_tokens::BODY_SIZE), ..Default::default() };',
    '}',
  ].join('\n'));
  expect(findings.map(f => [f.line, f.rule])).toEqual([[3, 'font-size'], [4, 'font-size']]);
  expect(findings[0].evidence).toBe('SIZE');
  expect(findings[1].evidence).toBe('14.');
});

test('shorthand and generic struct initializer fields are also sinks', () => {
  const findings = scan([
    'fn paint() {',
    ' let font_size = 14.; let _ = Style { font_size };',
    ' let _ = Style::<u8> { font_size: SOME_EXTERNAL };',
    '}',
  ].join('\n'));
  expect(findings.some(f => f.site === 'Style { font_size }' && f.evidence === '14.')).toBe(true);
  expect(findings.some(f => f.line === 3 && f.evidence === 'SOME_EXTERNAL')).toBe(true);
});

test('block expressions and unrecognized token forms fail closed', () => {
  const findings = scan([
    'fn paint() {',
    ' div().text_size({ px(14.) });',
    ' div().text_size(async { px(14.) });',
    ' div().text_size(my_macro!());',
    '}',
  ].join('\n'));
  expect(findings.map(f => f.line)).toEqual([2, 3, 4]);
});

test('a locally redefined conversion wrapper is not trusted', () => {
  const findings = scan('fn px(_: f32) -> f32 { 14. } fn paint() { div().text_size(px(crate::theme_tokens::BODY_SIZE)); }');
  expect(findings.map(f => f.evidence)).toEqual(['px']);
});

test('conversion wrappers require GPUI provenance and reject unknown qualified helpers', () => {
  const findings = scan([
    'use evil::px;',
    'fn paint() {',
    ' div().text_size(px(crate::theme_tokens::BODY_SIZE));',
    ' div().text_size(evil::px(crate::theme_tokens::BODY_SIZE));',
    ' div().text_size(evil::new(crate::theme_tokens::BODY_SIZE));',
    '}',
  ].join('\n'));
  expect(findings.map(f => f.line)).toEqual([3, 4, 5]);
  expect(scan('use gpui::px; fn paint() { div().text_size(px(crate::theme_tokens::BODY_SIZE)); }')).toEqual([]);
  expect(scan('use gpui::px; fn paint(px: impl Fn(f32) -> f32) { div().text_size(px(crate::theme_tokens::BODY_SIZE)); }').length).toBe(1);
});

test('forwarding exemption rejects a changed runtime origin', () => {
  const file = 'crates/herdr-shell/src/materialize/ansi_rows.rs';
  const source = readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  const before = 'let line_height = scaled_px(spec.line_height);';
  expect(source).toContain(before);
  const changed = source.replace(before, 'let line_height = suspicious(spec.line_height);');
  const findings = scanRust(file, changed);
  expect(findings.some(f => f.site === 'ClippedRows { line_height }')).toBe(true);
  expect(findings.some(f => f.site === 'line_height(line_height)')).toBe(true);
});

test('inline mark family forwarding is allowed only with its original provenance and no intervening mutation', () => {
  const file = 'vendor/gpui-kit/crates/base/src/text/node.rs';
  const source = readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  const familySink = findings => findings.filter(f => f.site === 'InlineHighlight { font_family }');
  expect(familySink(scanRust(file, source))).toEqual([]);
  const sink = '    InlineHighlight {\n        style: highlight,\n        font_family,';
  expect(source).toContain(sink);
  const changed = source.replace(sink, '    font_family = Some("Arial".into());\n' + sink);
  expect(familySink(scanRust(file, changed)).length).toBe(1);
  const role = '.unwrap_or_else(|| cx.theme().tokens.typography.mono),';
  expect(source).toContain(role);
  const wrongRole = source.replace(role, '.unwrap_or_else(|| "Arial".into()),');
  expect(familySink(scanRust(file, wrongRole)).length).toBe(1);
  const shadowed = source.replace('    let mut font_family = None;', '    let node_cx = suspicious();\n    let mut font_family = None;');
  expect(familySink(scanRust(file, shadowed)).length).toBe(1);
});

test('field declarations and function parameters are not styling decisions', () => {
  const findings = scan([
    'struct Style { font_size: Option<f32> }',
    'enum Example { Named { font_size: f32 } }',
    'fn example(font_size: f32) { let _x = font_size; }',
  ].join('\n'));
  expect(findings).toEqual([]);
});
