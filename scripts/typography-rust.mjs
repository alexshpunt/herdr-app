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

function literal(tokens, start, end, names, rule, depth = 0) {
  if (depth > 12) return;
  for (let i = start; i < end; i++) {
    const t = tokens[i];
    const previous = tokens[i - 1]?.value;
    const next = tokens[i + 1]?.value;
    const string = /^(?:(?:b|c)?r#*|b|c)?\"/.test(t.value);
    if ((rule === 'font-family' && string) || (rule !== 'font-family' && /^\d/.test(t.value))) return t;
    if (rule === 'font-weight' && t.value === 'FontWeight' && next === '::' && fixedWeights.test(tokens[i + 2]?.value)) return t;
    if (t.value === 'if') {
      // Only result branches, not a threshold used to choose between roles.
      let branch = boundary(tokens, i + 1, new Set(['{']));
      while (branch < end && tokens[branch].close !== undefined) {
        const close = tokens[branch].close;
        const evidence = literal(tokens, branch + 1, close, names, rule, depth + 1);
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
      // A call's argument is not generally a typography value. This lets
      // measured widths and role("name") retain their inputs.
      i = tokens[i + 1].close ?? i;
    } else if (identifier.test(t.value) && previous !== '.' && previous !== '::' && next !== '::' && next !== '.') {
      const value = names.get(t.value)?.findLast(binding => (binding.constant || binding.end <= i)
        && inScope(t, binding.scope));
      if (value) {
        const evidence = literal(tokens, value.start, value.end, names, rule, depth + 1);
        if (evidence) return evidence;
      }
    }
  }
}

function skipCfgTest(tokens, i) {
  if (tokens.slice(i, i + 7).map(token => token.value).join('') !== '#[cfg(test)]') return i;
  const end = boundary(tokens, i + 7, new Set(['{', ';']));
  return tokens[end]?.close ?? Math.min(end, tokens.length - 1);
}

export function scanRust(file, source) {
  const tokens = lex(source);
  const names = aliases(tokens);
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
          const evidence = literal(tokens, start, end, names, rule);
          if (evidence) report(rule, token.at, source.slice(token.at, tokens[next.close].end), evidence.value);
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
