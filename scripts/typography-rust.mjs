import { fieldRule, fixedMethods, scanCssDeclarations, styleMethods } from './typography-scan.mjs';

// Rust token trees, not a compiler: retain punctuation, skip comments and keep
// string literals intact. Match parentheses before looking at style arguments.
const tokenPattern = /\/\/[^\n]*|\/\*|(?:b|c)?r(#+)?\"[\s\S]*?\"\1|(?:b|c)?\"(?:\\[\s\S]|[^\"\\])*\"|(?:b)?'(?:\\.|[^'\n\\])'|(?:\d[\d_]*\.(?!\.)[\d_]*|\d[\d_]*)(?:[eE][+-]?\d+)?(?:[fiu](?:8|16|32|64|128|size))?|[a-zA-Z_]\w*|::|=>|->|\S/g;
const pairs = { '(': ')', '[': ']', '{': '}' };
const fixedWeights = /^(?:THIN|EXTRA_LIGHT|LIGHT|NORMAL|MEDIUM|SEMIBOLD|BOLD|EXTRA_BOLD|BLACK)$/;
const wrappers = new Set(['px', 'rems', 'relative', 'AbsoluteLength', 'DefiniteLength', 'FontWeight', 'Some', 'from', 'new', 'z']);
const identifier = /^[a-zA-Z_]\w*$/;

function lex(source) {
  const tokens = [];
  const stack = [];
  const pattern = new RegExp(tokenPattern);
  for (let match; (match = pattern.exec(source));) {
    const [value] = match;
    if (value.startsWith('//')) continue;
    if (value === '/*') {
      let depth = 1;
      const delimiters = /\/\*|\*\//g;
      delimiters.lastIndex = pattern.lastIndex;
      for (let next; depth && (next = delimiters.exec(source));) depth += next[0] === '/*' ? 1 : -1;
      pattern.lastIndex = depth ? source.length : delimiters.lastIndex;
      continue;
    }
    const token = { value, at: match.index, end: pattern.lastIndex, scope: stack.findLast(open => open.value === '{') };
    tokens.push(token);
    if (pairs[value]) {
      stack.push(token);
    } else if (stack.length && pairs[stack.at(-1).value] === value) {
      stack.pop().close = tokens.length - 1;
    }
  }
  return tokens;
}

// Harvest straight-line aliases (let/const); only refer to bindings visible at
// the use. Deliberately do not infer types or resolve imported central tokens.
function aliases(tokens) {
  const found = new Map();
  for (let i = 0; i < tokens.length; i++) {
    const start = tokens[i];
    if (start.value !== 'let' && start.value !== 'const') continue;
    const nameAt = tokens[i + 1]?.value === 'mut' ? i + 2 : i + 1;
    const name = tokens[nameAt]?.value;
    if (!name || !identifier.test(name)) continue;
    let next = nameAt + 1;
    if (tokens[next]?.value === ':') {
      while (tokens[next] && !['=', ';', '{', '}'].includes(tokens[next].value)) next++;
    }
    if (tokens[next]?.value !== '=') continue;
    const end = boundary(tokens, next + 1, new Set([';', '}']));
    const bindings = found.get(name) ?? [];
    bindings.push({ start: next + 1, end, scope: start.scope, constant: start.value === 'const' });
    found.set(name, bindings);
  }
  return found;
}

// The private table renderer forwards a size from its sole call site. Resolve
// that parameter to the argument rather than assuming it is a measurement.
function tableSizeParameter(file, tokens, names) {
  if (file !== 'vendor/gpui-kit/crates/base/src/text/node.rs') return;
  const declarations = tokens.flatMap((token, i) => token.value === 'fn' && tokens[i + 1]?.value === 'render_table' ? [i] : []);
  const calls = tokens.flatMap((token, i) => token.value === 'render_table' && tokens[i - 1]?.value !== 'fn'
    && tokens[i + 1]?.value === '(' ? [i] : []);
  if (declarations.length !== 1 || calls.length !== 1) return;
  const declaration = declarations[0];
  const paramsOpen = tokens[declaration + 2];
  if (paramsOpen?.value !== '(' || paramsOpen.close === undefined) return;
  const bodyAt = boundary(tokens, paramsOpen.close + 1, new Set(['{', ';']));
  const body = tokens[bodyAt];
  if (body?.value !== '{') return;
  let position = declaration + 3;
  let index = 0;
  for (; position < paramsOpen.close; index++) {
    const end = boundary(tokens, position, new Set([',', ')']));
    if (tokens[position]?.value === 'text_size' && tokens[position + 1]?.value === ':') break;
    position = end + 1;
  }
  if (position >= paramsOpen.close) return;
  const callOpen = tokens[calls[0] + 1];
  if (callOpen.close === undefined) return;
  let arg = calls[0] + 2;
  for (let n = 0; n < index && arg < callOpen.close; n++) arg = boundary(tokens, arg, new Set([',', ')'])) + 1;
  if (arg >= callOpen.close) return;
  const end = boundary(tokens, arg, new Set([',', ')']));
  const bindings = names.get('text_size') ?? [];
  bindings.push({ start: arg, end, scope: body, constant: true });
  names.set('text_size', bindings);
}

function functionBodyMatches(tokens, name, expected) {
  const declarations = tokens.flatMap((token, i) => token.value === 'fn' && tokens[i + 1]?.value === name ? [i] : []);
  if (declarations.length !== 1) return false;
  const open = tokens[declarations[0] + 2];
  if (open?.value !== '(' || open.close === undefined) return false;
  const start = boundary(tokens, open.close + 1, new Set(['{', ';']));
  const body = tokens[start];
  if (body?.value !== '{' || body.close === undefined) return false;
  const actual = tokens.slice(start, body.close + 1).map(token => token.value).join(' ');
  return actual === lex(expected).map(token => token.value).join(' ');
}

// Track the selected element of the heading metrics tuple to its central-role
// helper. An unrecognized destructure remains unresolved and fails closed.
function headingLineParameter(tokens, names) {
  const pattern = ['let', '(', '_', ',', 'line_height', ',', 'section_gap', ')', '=', 'heading_metrics', '(', '*', 'level', ')', ';'];
  const matches = [];
  for (let i = 0; i <= tokens.length - pattern.length; i++) {
    if (pattern.every((value, j) => tokens[i + j].value === value)) matches.push(i);
  }
  if (matches.length !== 1) return;
  const start = matches[0];
  const bindings = names.get('line_height') ?? [];
  bindings.push({ start: start + 9, end: start + 14, scope: tokens[start].scope, constant: false });
  names.set('line_height', bindings);
}

function boundary(tokens, start, ends) {
  let i = start;
  for (; i < tokens.length && !ends.has(tokens[i].value); i++) {
    i = tokens[i].close ?? i;
  }
  return i;
}

function inScope(token, scope) {
  if (!scope) return true;
  for (let current = token.scope; current; current = current.scope) {
    if (current === scope) return true;
  }
  return false;
}

function nativeThemeAlias(tokens, index, names, central) {
  if (!central.has('__native_theme_bindings')) return false;
  const token = tokens[index];
  const visible = name => names.get(name)?.findLast(binding => binding.end <= index && inScope(token, binding.scope));
  const expression = binding => binding && tokens.slice(binding.start, binding.end).map(part => part.value).join('');
  const chain = tokens.slice(index, index + 12).map(part => part.value).join('');
  if (token.value === 'typography' && chain.startsWith('typography.')
      && expression(visible('typography')) !== 'tokens.typography') return false;
  if (token.value !== 'typography' && !(token.value === 'tokens' && chain.startsWith('tokens.typography.'))) return false;
  return expression(visible('tokens')) === 'Theme::global(cx).tokens';
}

function literal(tokens, start, end, names, rule, depth = 0, strict = false, central = new Set()) {
  if (depth > 12) return strict ? tokens[start] : undefined;
  for (let i = start; i < end; i++) {
    const t = tokens[i];
    const previous = tokens[i - 1]?.value;
    const next = tokens[i + 1]?.value;
    const string = /^(?:(?:b|c)?r#*|b|c)?\"/.test(t.value);
    if ((rule === 'font-family' && string) || (rule !== 'font-family' && /^\d/.test(t.value))) return t;
    if (rule === 'font-weight' && t.value === 'FontWeight' && next === '::' && fixedWeights.test(tokens[i + 2]?.value)) return t;
    if (strict && identifier.test(t.value) && next === '::' && previous !== '::') {
      let last = i;
      while (tokens[last + 1]?.value === '::' && identifier.test(tokens[last + 2]?.value ?? '')) last += 2;
      const path = tokens.slice(i, last + 1).map(token => token.value).join('');
      if (/^[A-Z][A-Z_\d]*$/.test(tokens[last].value) && !path.startsWith('crate::theme_tokens::')) return tokens[last];
      if (last > i && /^[A-Z][A-Z_\d]*$/.test(tokens[last].value)) { i = last; continue; }
    }
    if (strict && identifier.test(t.value) && next === '.' && previous !== '.' && previous !== '::') {
      const chain = tokens.slice(i, Math.min(end, i + 14)).map(token => token.value).join('');
      const centralRole = chain.startsWith('cx.theme().tokens.typography.');
      const measurement = central.has('__node_measurements') && (chain.startsWith('window.text_style().font_family')
        || chain.startsWith('window.text_style().line_height_in_pixels(window.rem_size())'));
      if (!centralRole && !measurement && !nativeThemeAlias(tokens, i, names, central)) return t;
    }
    if (t.value === 'if') {
      // Only result branches, not a threshold used to choose between roles.
      let branch = boundary(tokens, i + 1, new Set(['{']));
      while (branch < end && tokens[branch].close !== undefined) {
        const close = tokens[branch].close;
        const evidence = literal(tokens, branch + 1, close, names, rule, depth + 1, strict, central);
        if (evidence) return evidence;
        i = close;
        if (tokens[close + 1]?.value !== 'else') break;
        if (tokens[close + 2]?.value === 'if') {
          branch = boundary(tokens, close + 3, new Set(['{']));
        } else {
          branch = close + 2;
        }
      }
    } else if (t.value === '{' && t.close !== undefined) {
      i = t.close;
    } else if (next === '(' && !wrappers.has(t.value)) {
      const close = tokens[i + 1].close;
      if (close === undefined) return t;
      const args = tokens.slice(i + 2, close).map(token => token.value).join('');
      if ((central.has('__heading_metrics') && t.value === 'heading_metrics' && args === '*level')
          || (central.has('__heading_size') && t.value === 'heading_size' && args === '*level,node_cx,window')) {
        i = close;
        continue;
      }
      // Window text style and its resolved line box are measured, not local choices.
      if (central.has('__node_measurements') && t.value === 'text_style' && previous === '.'
          && tokens[i - 2]?.value === 'window') {
        const tail = tokens.slice(close + 1, close + 12).map(token => token.value).join('');
        if (tail.startsWith('.line_height_in_pixels(window.rem_size())')) {
          i = close + 9;
          continue;
        }
        if (tail.startsWith('.font_family')) { i = close; continue; }
      }
      if (central.has('__node_measurements') && t.value === 'body_font_size'
          && tokens.slice(i + 2, close).map(token => token.value).join('') === 'node_cx,window') {
        i = close;
        continue;
      }
      // GPUI's theme typography is the central native role source.
      if (t.value === 'theme' && previous === '.' && tokens[i - 2]?.value === 'cx'
          && tokens.slice(close + 1, close + 5).map(token => token.value).join('') === '.tokens.typography') {
        i = close;
        continue;
      }
      if (strict) {
        const evidence = literal(tokens, i + 2, close, names, rule, depth + 1, strict, central);
        if (evidence) return evidence;
        // A helper's name alone does not establish that it returns a central
        // role. Unknown calls, including no-argument calls, need provenance.
        return t;
      }
      i = close;
    } else if (identifier.test(t.value) && !(next === '(' && wrappers.has(t.value))
        && previous !== '.' && previous !== '::' && next !== '::' && next !== '.') {
      const value = names.get(t.value)?.findLast(binding => (binding.constant || binding.end <= i)
        && inScope(t, binding.scope));
      if (value) {
        const evidence = literal(tokens, value.start, value.end, names, rule, depth + 1, strict, central);
        if (evidence) return evidence;
      } else if (strict && !central.has(t.value) && !['true', 'false', 'None', 'Some', 'self'].includes(t.value)) {
        return t;
      }
    }
  }
}

function skipCfgTest(tokens, i) {
  if (tokens.slice(i, i + 7).map(token => token.value).join('') !== '#[cfg(test)]') return i;
  const end = boundary(tokens, i + 7, new Set(['{', ';']));
  return tokens[end]?.close ?? Math.min(end, tokens.length - 1);
}

// Native bridges forward runtime-provided styles; they do not choose defaults.
// Keep exceptions tied to both the exact sink and, for aliases, their source.
function runtimeAdapter(file, site, evidence, source) {
  const key = `${file}|${site}|${evidence}`;
  const direct = new Set([
    'crates/herdr-shell/src/materialize.rs|text_size(text_view_font_size(size)?)|size',
    'crates/herdr-shell/src/runtime.rs|font_family(system_monospace_font())|system_monospace_font',
    'crates/herdr-shell/src/style.rs|text_size(absolute!())|absolute',
    'crates/herdr-shell/src/style.rs|font_family(first()?.as_str()?.to_owned())|first',
    'crates/herdr-shell/src/style.rs|font_weight(font_weight(number!(), name)?)|number',
    'crates/herdr-shell/src/style.rs|line_height(line_height(first()?, name)?)|first',
    'src/terminal.rs|font_metrics(id)|id', // font-system query, not a style setter
    'vendor/gpui-kit/crates/base/src/styled.rs|font_weight(gpui::FontWeight::$weight)|weight', // macro parameter
    'vendor/gpui-kit/crates/base/src/text/inline.rs|font_size(font_size, rem_size)|font_size', // unit conversion
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|font_size(font_size, rem_size)|text_style', // measured font conversion
    'vendor/gpui-kit/crates/base/src/plot/axis.rs|font_size(label.font_size)|label', // forwards caller-configured label
    'vendor/gpui-kit/crates/base/src/text/inline_object.rs|text_size(self.font_size)|self', // measured inline object style
    'vendor/gpui-kit/crates/base/src/text/inline_object.rs|line_height(self.metrics.size.height)|self', // measured object height
  ]);
  if (direct.has(key)) return true;
  const normalized = source.replace(/\s+/g, ' ');
  const aliases = new Map([
    ['crates/herdr-shell/src/materialize/ansi_rows.rs|text_size(font_size)|spec', 'let font_size = scaled_px(spec.font.size_dip);'],
    ['crates/herdr-shell/src/materialize/ansi_rows.rs|line_height(line_height)|spec', 'let line_height = scaled_px(spec.line_height);'],
    ['crates/herdr-shell/src/materialize/components/editor.rs|font_family(font_family)|font_family', 'let font_family = font_family .map(Into::into) .unwrap_or_else(|| typography.mono.clone());'],
    ['crates/herdr-shell/src/materialize/components/editor.rs|text_size(font_size)|font_size', 'let font_size = font_size .map(crate::value::scaled_px) .unwrap_or(typography.mono_md.size);'],
  ]);
  const declaration = aliases.get(key);
  return declaration !== undefined && normalized.includes(declaration);
}

export function scanRust(file, source) {
  const tokens = lex(source);
  const names = aliases(tokens);
  tableSizeParameter(file, tokens, names);
  // FPS typography is defined centrally in this crate, not in its consumers.
  const central = new Set(file === 'vendor/gpui-kit/crates/fps/src/monitor.rs'
    ? ['DEFAULT_FONT', 'FIGURE_SIZE', 'HEADLINE_LINE', 'TEXT_SIZE'] : []);
  if (['crates/herdr-shell/src/materialize/components/tooltip.rs', 'crates/herdr-shell/src/root.rs'].includes(file)) {
    central.add('__native_theme_bindings');
  }
  const measurementHelper = 'fn body_font_size(node_cx: &NodeContext, window: &Window) -> Pixels { if node_cx.body_font_size > Pixels::ZERO { node_cx.body_font_size } else { window.text_style().font_size.to_pixels(window.rem_size()) } }';
  if (file === 'vendor/gpui-kit/crates/base/src/text/node.rs' && source.replace(/\s+/g, ' ').includes(measurementHelper)) {
    central.add('__node_measurements');
  }
  if (file === 'vendor/gpui-kit/crates/base/src/text/node.rs') {
    const metrics = `{
      let index = match level { 1..=5 => usize::from(level - 1), _ => 5, };
      crate::theme_tokens::LEGACY_HEADING_METRICS[index]
    }`;
    const size = `{
      node_cx.style.heading(level).text.font_size.map_or_else(
        || {
          let ratio = if node_cx.style.unified_typography() {
            let index = match level { 1..=3 => usize::from(level - 1), _ => 3, };
            crate::theme_tokens::UNIFIED_HEADING_SCALES[index]
          } else {
            heading_metrics(level).0
          };
          body_font_size(node_cx, window) * ratio
        },
        |size| size.to_pixels(window.rem_size()),
      )
    }`;
    if (functionBodyMatches(tokens, 'heading_metrics', metrics)) {
      central.add('__heading_metrics');
      headingLineParameter(tokens, names);
      if (central.has('__node_measurements') && functionBodyMatches(tokens, 'heading_size', size)) {
        central.add('__heading_size');
      }
    }
  }
  const findings = [];
  function report(rule, at, site, evidence) {
    const lineStart = source.lastIndexOf('\n', at - 1) + 1;
    findings.push({ file, rule, line: source.slice(0, lineStart).split('\n').length, column: at - lineStart + 1, site, evidence });
  }
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i];
    if (token.value === '#') {
      const end = skipCfgTest(tokens, i);
      if (i !== end) { i = end; continue; }
    }
    const next = tokens[i + 1];
    const previous = tokens[i - 1]?.value;
    if (previous === '.' && next?.value === '(') {
      const fixed = fixedMethods.get(token.value);
      const method = styleMethods.get(token.value);
      if (fixed) report(fixed, token.at, token.value + '()', '');
      if (method) {
        const [rule, argIndex] = method;
        let start = i + 2;
        for (let arg = 0; arg < argIndex && start < next.close; arg++) {
          const separator = boundary(tokens, start, new Set([',', ')']));
          start = tokens[separator]?.value === ',' ? separator + 1 : next.close;
        }
        if (start < next.close) {
          const end = Math.min(next.close, boundary(tokens, start, new Set([',', ')'])));
          const evidence = literal(tokens, start, end, names, rule, 0, true, central);
          const site = source.slice(token.at, tokens[next.close].end);
          if (evidence && !runtimeAdapter(file, site, evidence.value, source)) report(rule, token.at, site, evidence.value);
        }
      }
    }
    const rule = fieldRule(token.value);
    if (rule && (next?.value === ':' || next?.value === '=')) {
      const start = i + 2;
      const end = boundary(tokens, start, new Set([',', ';', '}', ')']));
      const evidence = literal(tokens, start, end, names, rule);
      if (evidence) report(rule, token.at, source.slice(token.at, tokens[end - 1]?.end ?? token.end), evidence.value);
    }
    // Embedded Rust HTML and CSS are opaque data to the Rust lexer.
    const raw = /^(?:r(#*)\"([\s\S]*)\"\1|\"([\s\S]*)\")$/.exec(token.value);
    if (raw && /line-height|font(?:-size|-family|-weight)?\s*:/.test(token.value)) {
      const content = raw[2] ?? raw[3];
      for (const found of scanCssDeclarations(content)) {
        report(found.rule, token.at + token.value.indexOf('"') + 1 + found.index, found.site, '');
      }
    }
  }
  return findings;
}
