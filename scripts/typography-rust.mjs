import { fieldRule, fixedMethods, scanCssDeclarations, styleMethods } from './typography-scan.mjs';

// Rust token trees, not a compiler: retain punctuation, skip comments and keep
// string literals intact. Match parentheses before looking at style arguments.
const tokenPattern = /\/\/[^\n]*|\/\*|(?:b|c)?r(#+)?\"[\s\S]*?\"\1|(?:b|c)?\"(?:\\[\s\S]|[^\"\\])*\"|(?:b)?'(?:\\.|[^'\n\\])'|(?:\d[\d_]*\.(?!\.)[\d_]*|\d[\d_]*)(?:[eE][+-]?\d+)?(?:[fiu](?:8|16|32|64|128|size))?|[a-zA-Z_]\w*|::|=>|->|\S/g;
const pairs = { '(': ')', '[': ']', '{': '}' };
const fixedWeights = /^(?:THIN|EXTRA_LIGHT|LIGHT|NORMAL|MEDIUM|SEMIBOLD|BOLD|EXTRA_BOLD|BLACK)$/;
const wrappers = new Set(['px', 'rems', 'relative', 'AbsoluteLength', 'DefiniteLength', 'FontWeight', 'Some']);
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
    const initialized = tokens[next]?.value === '=';
    if (!initialized && tokens[next]?.value !== ';') continue;
    const expressionStart = initialized ? next + 1 : next;
    const end = initialized ? boundary(tokens, expressionStart, new Set([';', '}'])) : next;
    const bindings = found.get(name) ?? [];
    bindings.push({
      start: expressionStart, end, scope: start.scope, constant: start.value === 'const',
      opaque: tokens[i + 1]?.value === 'mut' || !initialized,
    });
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

// Only initializer fields are sinks. Exclude struct/enum definitions and
// function parameters; their `name: Type` syntax does not set a value.
function isFieldInitializer(tokens, index) {
  const scope = tokens[index].scope;
  if (!scope) return false;
  const open = tokens.indexOf(scope);
  const after = tokens[scope.close + 1]?.value;
  if (['=>', 'in', '='].includes(after) || (after === ')' && ['=>', '='].includes(tokens[scope.close + 2]?.value))) return false;
  for (let j = open + 1; j < index; j++) {
    if (tokens[j].value === '(' && tokens[j].close >= index) return false;
  }
  for (let ancestor = scope; ancestor; ancestor = ancestor.scope) {
    const at = tokens.indexOf(ancestor);
    const prefix = tokens.slice(Math.max(0, at - 5), at).map(token => token.value);
    if (prefix.includes('struct') || prefix.includes('enum') || prefix.includes('trait')) return false;
  }
  // A generic struct literal has a turbofish (`Type::<T> { ... }`); a
  // function body with a generic return type does not.
  if (tokens[open - 1]?.value === '>') {
    let depth = 1;
    for (let j = open - 2; j >= 0; j--) {
      if (tokens[j].value === '>') depth++;
      if (tokens[j].value === '<' && --depth === 0) return tokens[j - 1]?.value === '::';
    }
    return false;
  }
  return identifier.test(tokens[open - 1]?.value ?? '');
}

function nativeThemeAlias(tokens, index, names, central) {
  if (!central.has('__native_theme_bindings')) return false;
  const token = tokens[index];
  const visible = name => names.get(name)?.findLast(binding => binding.end <= index && inScope(token, binding.scope));
  const expression = binding => binding && !binding.opaque && tokens.slice(binding.start, binding.end).map(part => part.value).join('');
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
    if (strict && next === '(' && wrappers.has(t.value)) {
      const qualified = previous === '::';
      const trustedPath = qualified && tokens[i - 2]?.value === 'gpui' && !central.has('__shadowed_gpui');
      const trustedName = !qualified && (t.value === 'Some' || central.has(`__trusted_${t.value}`));
      if (central.has(`__shadowed_${t.value}`) || (!trustedPath && !trustedName)) return t;
    }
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
      // A block is a value expression, not a harmless grouping. We do not
      // resolve its local control flow, so require a central token instead.
      if (strict) return t;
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
        // A mutable or deferred binding may have been assigned since its
        // declaration. Initializer provenance alone is not safe to reuse.
        if (strict && value.opaque) return t;
        const evidence = literal(tokens, value.start, value.end, names, rule, depth + 1, strict, central);
        if (evidence) return evidence;
      } else if (strict && !central.has(t.value) && !['true', 'false', 'None', 'Some', 'self'].includes(t.value)) {
        return t;
      }
    } else if (strict && !identifier.test(t.value)
        && !['(', ')', ',', '.', '::', '*', '/', '+', '-', '?', '&'].includes(t.value)) {
      // Unknown token-tree forms are not evidence of a resolved role.
      return t;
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
    'vendor/gpui-kit/crates/base/src/styled.rs|font_weight(gpui::FontWeight::$weight)|$', // macro parameter
    'vendor/gpui-kit/crates/base/src/text/inline.rs|font_size(font_size, rem_size)|font_size', // unit conversion
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|font_size(font_size, rem_size)|text_style', // measured font conversion
    'vendor/gpui-kit/crates/base/src/plot/axis.rs|font_size(label.font_size)|label', // forwards caller-configured label
    'vendor/gpui-kit/crates/base/src/text/inline_object.rs|text_size(self.font_size)|self', // measured inline object style
    'vendor/gpui-kit/crates/base/src/text/inline_object.rs|line_height(self.metrics.size.height)|self', // measured object height
  ]);
  if (direct.has(key)) return true;
  // These exact sites forward live roles, authored highlight metadata or
  // measured renderer metrics; changing an expression requires re-review.
  const compact = `${file}|${site.replace(/\s+/g, '')}|${evidence}`;
  const forwarding = new Set([
    'crates/herdr-shell/src/engine/quickjs/theme_api.rs|line_height=gpui::px(line_height)|line_height',
    'crates/herdr-shell/src/entities.rs|font_family:options.font_family|options',
    'crates/herdr-shell/src/entities.rs|font_size:options.font_size|options',
    'crates/herdr-shell/src/materialize.rs|font_family=Some(role.family.clone())|role',
    'crates/herdr-shell/src/materialize.rs|font_size=Some(scaled_px(role.size_dip).into())|role',
    'crates/herdr-shell/src/materialize.rs|font_weight=Some(role.weight)|role',
    'crates/herdr-shell/src/materialize.rs|line_height=Some(scaled_px(height).into())|height',
    'crates/herdr-shell/src/materialize.rs|font_size=behavior.static_code_font_size.map(Into::into).or(refinement.text.font_size)|behavior',
    'crates/herdr-shell/src/syntax.rs|font_weight:style.font_style.contains(FontStyle::BOLD).then_some(gpui::FontWeight::BOLD)|style',
    'src/layout_sync.rs|font_size=n.look.font_size|n',
    'src/layout_sync.rs|font_size=Some(font_size)|font_size',
    'src/layout_sync.rs|font_size=f.look.font_size|f',
    'vendor/gpui-kit/crates/base/src/input/base/element.rs|line_height:last_layout.line_height|last_layout',
    'vendor/gpui-kit/crates/base/src/input/base/tab_stops.rs|font_size:layout.font_size|layout',
    'vendor/gpui-kit/crates/base/src/plot/axis.rs|font_size:TEXT_SIZE.into()|TEXT_SIZE',
    'vendor/gpui-kit/crates/base/src/plot/axis.rs|font_size=font_size.into()|font_size',
    'vendor/gpui-kit/crates/base/src/plot/label.rs|font_size:TEXT_SIZE.into()|TEXT_SIZE',
    'vendor/gpui-kit/crates/base/src/plot/label.rs|font_size=font_size.into()|font_size',
    'vendor/gpui-kit/crates/base/src/plot/label.rs|font_weight=font_weight|font_weight',
    'vendor/gpui-kit/crates/base/src/text/editor_host.rs|line_height:layout.line_height()|layout',
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|line_height:window.line_height()|window',
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|font_size=font_size.into()|font_size',
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|line_height=(fragment_size.height-insets.top-insets.bottom).into()|fragment_size',
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|font_size:segment_font_size|text_style',
    'vendor/gpui-kit/crates/base/src/text/inline_object.rs|line_height:bounds.size.height|bounds',
    'vendor/gpui-kit/crates/base/src/text/inline.rs|font_family=other.font_family.clone()|other',
    'vendor/gpui-kit/crates/base/src/text/inline.rs|line_height:layout.line_height()|layout',
    'vendor/gpui-kit/crates/base/src/text/inline.rs|line_height:window.line_height()|window',
    'vendor/gpui-kit/crates/base/src/text/node.rs|font_weight=Some(weight)|weight',
    'vendor/gpui-kit/crates/base/src/text/node.rs|font_weight=Some(node_cx.style.strong_weight().unwrap_or(crate::theme_tokens::LEGACY_STRONG_WEIGHT),)|node_cx',
    'vendor/gpui-kit/crates/base/src/text/node.rs|font_weight:ifmark.bold&&node_cx.style.strong_weight().is_some(){node_cx.style.code_emphasis_weight().or(highlight.font_weight)}else{style.text.font_weight}|node_cx',
    'crates/herdr-shell/src/engine/quickjs/mod.rs|AnsiRowsSpec{line_height}|line_height',
    'crates/herdr-shell/src/syntax.rs|HighlightStyle{font_weight}|matches',
    'vendor/gpui-kit/crates/base/src/input/base/element.rs|LastLayout{line_height}|window',
    'vendor/gpui-kit/crates/base/src/input/base/element.rs|LongestLineKey{text_size}|style',
    'vendor/gpui-kit/crates/base/src/input/base/state.rs|Self{line_height}|line_height',
    'vendor/gpui-kit/crates/base/src/input/base/token_presentation.rs|InlineTokenContext{line_height}|line_height',
    'vendor/gpui-kit/crates/base/src/text/inline_element.rs|Self{font_size}|font_size',
    'vendor/gpui-kit/crates/base/src/text/inline_element.rs|Self{line_height}|line_height',
    'vendor/gpui-kit/crates/base/src/text/inline_flow.rs|Text{font_size}|text_style',
    'vendor/gpui-kit/crates/base/src/text/inline_object.rs|Self{font_size}|style',
  ]);
  if (forwarding.has(compact)) return true;
  const normalized = source.replace(/\s+/g, ' ');
  if (compact === 'vendor/gpui-kit/crates/base/src/text/node.rs|font_size:Some(text_size.into())|text_size'
      && normalized.includes('let text_size = if node_cx.style.unified_typography() { body_size } else { body_size * crate::theme_tokens::LEGACY_TABLE_TEXT_SCALE };')
      && normalized.includes('let body_size = body_font_size(node_cx, window);')) return true;
  const aliases = new Map([
    ['crates/herdr-shell/src/materialize/ansi_rows.rs|text_size(font_size)|spec', 'let font_size = scaled_px(spec.font.size_dip);'],
    ['crates/herdr-shell/src/materialize/ansi_rows.rs|line_height(line_height)|spec', 'let line_height = scaled_px(spec.line_height);'],
    ['crates/herdr-shell/src/materialize/ansi_rows.rs|ClippedRows { line_height }|spec', 'let line_height = scaled_px(spec.line_height);'],
    ['crates/herdr-shell/src/materialize/components/editor.rs|font_family(font_family)|font_family', 'let font_family = font_family .map(Into::into) .unwrap_or_else(|| typography.mono.clone());'],
    ['crates/herdr-shell/src/materialize/components/editor.rs|text_size(font_size)|font_size', 'let font_size = font_size .map(crate::value::scaled_px) .unwrap_or(typography.mono_md.size);'],
  ]);
  const declaration = aliases.get(key);
  return declaration !== undefined && normalized.includes(declaration);
}

// This renderer forwards either the inline-code role's configured family or
// its central mono fallback. Its conditional assignment is not straight-line
// aliasing: recognize the complete token sequence through the sink, so an
// added assignment or a changed source fails closed rather than trusting mut.
function isMarkFamilyForwarding(file, tokens, index) {
  if (file !== 'vendor/gpui-kit/crates/base/src/text/node.rs'
      || tokens[index].value !== 'font_family'
      || tokens[index - 1]?.value !== ',' || tokens[index + 1]?.value !== ',') return false;
  const expected = `fn mark_highlight(mark: &TextMark, node_cx: &NodeContext, cx: &App) -> InlineHighlight {
    let mut highlight = HighlightStyle::default();
    if mark.bold {
      highlight.font_weight = Some(node_cx.style.strong_weight().unwrap_or(crate::theme_tokens::LEGACY_STRONG_WEIGHT),);
    }
    if mark.italic { highlight.font_style = Some(FontStyle::Italic); }
    if mark.strikethrough {
      highlight.strikethrough = Some(gpui::StrikethroughStyle { thickness: gpui::px(1.), ..Default::default() });
    }
    if mark.underline {
      highlight.underline = Some(gpui::UnderlineStyle { thickness: gpui::px(1.), ..Default::default() });
    }
    let mut font_family = None;
    if mark.code {
      highlight = highlight.highlight(node_cx.style.inline_code_highlight());
      let style = node_cx.style.inline_code_style();
      highlight = highlight.highlight(HighlightStyle {
        color: style.text.color,
        font_weight: if mark.bold && node_cx.style.strong_weight().is_some() {
          node_cx.style.code_emphasis_weight().or(highlight.font_weight)
        } else { style.text.font_weight },
        font_style: style.text.font_style,
        underline: style.text.underline,
        strikethrough: style.text.strikethrough,
        ..Default::default()
      });
      font_family = Some(style.text.font_family.clone().unwrap_or_else(|| cx.theme().tokens.typography.mono),);
    }
    if let Some(color) = mark.highlight {
      highlight.background_color = Some(color);
      if color.a > 0.0 {
        highlight.color = Some(mark_text_color(color, cx.theme().tokens.colors.background));
      }
    }
    InlineHighlight { style: highlight, font_family`;
  const pattern = lex(expected).map(token => token.value);
  const start = index + 1 - pattern.length;
  if (start < 0 || !pattern.every((value, offset) => tokens[start + offset].value === value)) return false;
  // The initializer and sink must belong to the same function scope.
  const bodyAt = boundary(tokens, tokens[start + 2].close + 1, new Set(['{', ';']));
  const scope = tokens[bodyAt];
  return scope?.value === '{' && tokens[index].scope?.scope === scope;
}

export function scanRust(file, source) {
  const tokens = lex(source);
  const names = aliases(tokens);
  tableSizeParameter(file, tokens, names);
  // FPS typography is defined centrally in this crate, not in its consumers.
  const central = new Set(file === 'vendor/gpui-kit/crates/fps/src/monitor.rs'
    ? ['DEFAULT_FONT', 'FIGURE_SIZE', 'HEADLINE_LINE', 'TEXT_SIZE'] : []);
  for (const name of wrappers) if (names.has(name)) central.add(`__shadowed_${name}`);
  for (let i = 0; i + 1 < tokens.length; i++) {
    if (tokens[i].value === 'fn' && wrappers.has(tokens[i + 1].value)) central.add(`__shadowed_${tokens[i + 1].value}`);
    if (wrappers.has(tokens[i].value) && tokens[i + 1].value === ':'
        && ['(', ',', '|'].includes(tokens[i - 1]?.value)) central.add(`__shadowed_${tokens[i].value}`);
    if (tokens[i].value === 'mod' && tokens[i + 1].value === 'gpui') central.add('__shadowed_gpui');
    if (tokens[i].value !== 'use') continue;
    const end = boundary(tokens, i + 1, new Set([';']));
    const parts = tokens.slice(i + 1, end).map(token => token.value);
    const trusted = parts[0] === 'gpui';
    if (!trusted && parts.includes('gpui')) central.add('__shadowed_gpui');
    for (const name of wrappers) {
      const pos = parts.indexOf(name);
      if (pos < 0 || parts[pos + 1] === 'as') continue;
      central.add(`__${trusted ? 'trusted' : 'shadowed'}_${name}`);
    }
    if (trusted && parts.includes('*')) for (const name of wrappers) central.add(`__trusted_${name}`);
    i = end;
  }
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
    if (rule && [',', '}'].includes(next?.value) && ['{', ','].includes(previous) && isFieldInitializer(tokens, i)) {
      const evidence = literal(tokens, i, i + 1, names, rule, 0, true, central);
      const scopeOpen = tokens.indexOf(token.scope);
      const site = `${tokens[scopeOpen - 1]?.value} { ${token.value} }`;
      if (evidence && !isMarkFamilyForwarding(file, tokens, i)
          && !runtimeAdapter(file, site, evidence.value, source)) report(rule, token.at, site, evidence.value);
    }
    if (rule && (next?.value === ':' || (next?.value === '=' && tokens[i + 2]?.value !== '='))) {
      const start = i + 2;
      const end = boundary(tokens, start, new Set([',', ';', '}', ')']));
      const strict = next.value === ':' ? isFieldInitializer(tokens, i) : previous === '.';
      const evidence = literal(tokens, start, end, names, rule, 0, strict, central);
      const site = source.slice(token.at, tokens[end - 1]?.end ?? token.end);
      if (evidence && !runtimeAdapter(file, site, evidence.value, source)) report(rule, token.at, site, evidence.value);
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
