import ts from 'typescript';

const { SyntaxKind: K } = ts;
export const fields = new Map([
  ['fontfamily', 'font-family'],
  ['fontweight', 'font-weight'],
  ['fontsize', 'font-size'],
  ['textsize', 'font-size'],
  ['lineheight', 'line-height'],
]);

const spelling = name => name.replace(/[-_]/g, '').toLowerCase();
export const fieldRule = name => fields.get(spelling(name));
const settingRule = name => fields.get(spelling(name).replace(/^(ui|terminal|mono)/, '').replace(/pt$/, ''));

export const styleMethods = new Map([
  ['font_family', ['font-family', 0]],
  ['font_metrics', ['font-family', 0]],
  ['font_size', ['font-size', 0]],
  ['font_weight', ['font-weight', 0]],
  ['text_size', ['font-size', 0]],
  ['static_code', ['font-size', 1]],
  ['inline_code_style', ['font-size', 3]],
  ['line_height', ['line-height', 0]],
]);
export const fixedMethods = new Map([
  ...['black', 'bold', 'extrabold', 'extralight', 'light', 'medium', 'normal', 'semibold', 'thin']
    .map(weight => [`font_${weight}`, 'font-weight']),
  ...['2xl', '3xl', 'base', 'lg', 'sm', 'xl', 'xs'].map(size => [`text_${size}`, 'font-size']),
]);
const lengthWrappers = new Set(['uiSize', 'uiPixels', 'uiText', 'px', 'pt', 'rem', 'textExtent', 'u', 'pixels', 'rems', 'relative']);
const literalOperators = new Set([
  K.PlusToken, K.MinusToken, K.AsteriskToken, K.AsteriskAsteriskToken, K.SlashToken, K.PercentToken,
  K.QuestionQuestionToken, K.BarBarToken,
]);

function nameOf(node) {
  if (!node) return '';
  if (ts.isIdentifier(node) || ts.isStringLiteralLike(node)) return node.text;
  return ts.isComputedPropertyName(node) && ts.isStringLiteralLike(node.expression)
    ? node.expression.text
    : '';
}

function memberOf(node) {
  if (ts.isPropertyAccessExpression(node)) return nameOf(node.name);
  return ts.isElementAccessExpression(node) && ts.isStringLiteralLike(node.argumentExpression)
    ? node.argumentExpression.text
    : '';
}

function initializer(node, checker) {
  if (!checker) return undefined;
  const declaration = checker.getSymbolAtLocation(node)?.valueDeclaration;
  if (declaration && ts.isVariableDeclaration(declaration) && declaration.getSourceFile() === node.getSourceFile()
      && declaration.parent.flags & ts.NodeFlags.Const) return declaration.initializer;
}

function literals(node, rule, checker, trail = new Set()) {
  if (!node || trail.has(node)) return [];
  const find = value => literals(value, rule, checker, new Set(trail).add(node));
  if (ts.isNumericLiteral(node) || ts.isStringLiteralLike(node)) return [node];
  if (ts.isIdentifier(node)) return find(initializer(node, checker));
  if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node) || ts.isTypeAssertionExpression(node)
      || ts.isSatisfiesExpression(node) || ts.isNonNullExpression(node)) return find(node.expression);
  if (ts.isPrefixUnaryExpression(node) && [K.PlusToken, K.MinusToken].includes(node.operator)) return find(node.operand);
  if (ts.isConditionalExpression(node)) return [...find(node.whenTrue), ...find(node.whenFalse)];
  if (ts.isBinaryExpression(node)) {
    const operator = node.operatorToken.kind;
    if (operator === K.AmpersandAmpersandToken) return find(node.right);
    if (literalOperators.has(operator)) return [...find(node.left), ...find(node.right)];
  }
  if (ts.isArrayLiteralExpression(node)) return node.elements.flatMap(find);
  if (ts.isCallExpression(node) && lengthWrappers.has(nameOf(node.expression))) return find(node.arguments[0]);
  if (ts.isTemplateExpression(node)) {
    const staticText = node.head.text + node.templateSpans.map(span => span.literal.text).join('');
    if (rule === 'font-family' ? /[\p{L}\p{N}]/u.test(staticText) : /\d/.test(staticText)) return [node];
    return node.templateSpans.flatMap(span => find(span.expression));
  }
  return [];
}

function isSettingsMember(node) {
  if (ts.isParenthesizedExpression(node)) return isSettingsMember(node.expression);
  if (!memberOf(node)) return false;
  return ts.isCallExpression(node.expression) && nameOf(node.expression.expression) === 'settings';
}

const cssGlobals = /^(?:inherit|initial|unset|revert(?:-layer)?|var\(--[^,)]+\))$/i;
const genericFaces = new Set([
  'serif', 'sans-serif', 'system-ui', 'monospace', 'cursive', 'fantasy', 'math', 'emoji', 'fangsong',
  'ui-serif', 'ui-sans-serif', 'ui-monospace', 'ui-rounded',
]);

// Template substitutions become numbered placeholders before scanning. This
// lets the same declaration mix role fields, locally aliased values and CSS
// grammar (for example a px suffix) without treating the suffix as a value.
export function scanCssDeclarations(input, substitutions = [], resolve = () => []) {
  const clean = input.replace(/\/\*[\s\S]*?\*\//g, match => match.replace(/[^\n]/g, ' '));
  const declarations = /(?:^|[;{\n"'])\s*(font(?:-size|-family|-weight)?|line-height)\s*:\s*([^;{}\n]+)/gi;
  const findings = [];
  for (const match of clean.matchAll(declarations)) {
    const property = match[1].toLowerCase();
    const raw = match[2].trim().replace(/\s*!important\s*$/, '').trim();
    if (cssGlobals.test(raw)) continue;
    const evidence = [...raw.matchAll(/⟦(\d+)⟧/g)]
      .flatMap(([, index]) => resolve(substitutions[Number(index)], property));
    const value = raw.replace(/⟦\d+⟧(?:[a-z%]+\b)?/gi, '').trim();
    const hasLiteral = value && (property === 'font-family'
      ? value.split(',').some(face => {
        face = face.trim();
        return face && !genericFaces.has(face) && !cssGlobals.test(face);
      })
      : /(?:\d|\b(?:normal|bold(?:er)?|lighter|smaller|larger|x{0,2}-?(?:small|large)|medium)\b)/i.test(value));
    if (hasLiteral || evidence.length) {
      findings.push({
        rule: property,
        index: match.index + match[0].indexOf(match[1]),
        site: property + ': ' + raw,
        evidence,
      });
    }
  }
  return findings;
}

export function isModSource(file) {
  return /\.(?:[cm]?[jt]s|[jt]sx)$/.test(file) && !/\.d\.[cm]?ts$/.test(file);
}

// Read only local source and bind identifiers for same-file const references; no type checking or module resolution.
export function scanTypography(files) {
  const options = { allowJs: true, noLib: true, noResolve: true, target: ts.ScriptTarget.Latest };
  const host = ts.createCompilerHost(options);
  host.getSourceFile = file => files.has(file)
    ? ts.createSourceFile(file, files.get(file), options.target, true)
    : undefined;
  const program = ts.createProgram([...files.keys()], options, host);
  const checker = program.getTypeChecker();
  const violations = [];

  for (const [file] of files) {
    const source = program.getSourceFile(file);
    const [error] = program.getSyntacticDiagnostics(source);
    if (error) {
      const { line } = source.getLineAndCharacterOfPosition(error.start);
      throw new Error(`${file}:${line + 1}: ${ts.flattenDiagnosticMessageText(error.messageText, ' ')}`);
    }
    function contextOf(node) {
      // Ignore line numbers and neighboring style calls so fixes can remove entries one at a time.
      const scopes = [];
      for (let parent = node.parent; parent; parent = parent.parent) {
        if (ts.isFunctionLike(parent)) {
          const owner = parent.name ?? (ts.isVariableDeclaration(parent.parent) || ts.isPropertyAssignment(parent.parent)
            ? parent.parent.name : undefined);
          if (owner) scopes.unshift(nameOf(owner));
        }
      }
      return scopes.join(' > ');
    }
    function report(rule, startNode, endNode, values) {
      const start = startNode.getStart(source);
      const { line, character } = source.getLineAndCharacterOfPosition(start);
      const site = source.text.slice(start, endNode.end).replace(/\r?\n\s*/g, ' ');
      // Include resolved values so changing a const behind a grandfathered use still fails.
      const evidence = values.map(value => value.getText(source)).join(', ');
      violations.push({ file, line: line + 1, column: character + 1, rule, context: contextOf(startNode), site, evidence });
    }
    function check(rule, startNode, endNode, value, resolve = true) {
      if (!rule) return;
      const values = literals(value, rule, resolve ? checker : undefined);
      if (values.length) report(rule, startNode, endNode, values);
    }
    function visit(node) {
      if (ts.isCallExpression(node)) {
        const name = memberOf(node.expression);
        const first = node.expression.name ?? node.expression.argumentExpression ?? node.expression;
        if (fixedMethods.has(name)) {
          report(fixedMethods.get(name), first, node, []);
        } else {
          const style = styleMethods.get(name);
          if (style) {
            const [rule, argIndex] = style;
            check(rule, first, node, node.arguments[argIndex]);
          }
        }
      } else if (ts.isPropertyAssignment(node)) {
        check(fieldRule(nameOf(node.name)), node.name, node, node.initializer);
      } else if (ts.isBinaryExpression(node) && node.operatorToken.kind === K.EqualsToken && memberOf(node.left)) {
        check(fieldRule(memberOf(node.left)), node.left, node, node.right);
      } else if (ts.isVariableDeclaration(node) && ts.isIdentifier(node.name)) {
        check(fieldRule(node.name.text), node.name, node, node.initializer, false);
      } else if (ts.isBinaryExpression(node) && [K.QuestionQuestionToken, K.BarBarToken].includes(node.operatorToken.kind)
          && isSettingsMember(node.left)) {
        const left = ts.skipParentheses(node.left);
        check(settingRule(memberOf(left)), node, node, node.right);
      }
      if (ts.isTemplateExpression(node) || ts.isStringLiteralLike(node)) {
        const spans = ts.isTemplateExpression(node) ? node.templateSpans : [];
        const input = ts.isTemplateExpression(node)
          ? node.head.rawText + spans.map((span, i) => '⟦' + i + '⟧' + span.literal.rawText).join('')
          : node.rawText ?? node.text;
        const css = scanCssDeclarations(input, spans.map(span => span.expression), (expr, rule) => literals(expr, rule, checker));
        for (const finding of css) {
          const position = node.getStart(source) + 1 + finding.index;
          const { line, character } = source.getLineAndCharacterOfPosition(position);
          violations.push({
            file, line: line + 1, column: character + 1, rule: finding.rule,
            site: finding.site, evidence: finding.evidence.map(value => value.getText(source)).join(', '),
          });
        }
      }
      ts.forEachChild(node, visit);
    }
    visit(source);
  }
  return violations.sort((a, b) => a.file.localeCompare(b.file) || a.line - b.line || a.column - b.column);
}
