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

function herdrImport(node, checker, exported) {
  const declaration = checker?.getSymbolAtLocation(node)?.declarations?.[0];
  if (!declaration || !ts.isImportSpecifier(declaration)) return false;
  const imported = declaration.propertyName?.text ?? declaration.name.text;
  const source = declaration.parent.parent.parent;
  return imported === exported && ts.isImportDeclaration(source) && source.moduleSpecifier.text === 'herdr';
}

// These expressions serialize the browser's injected central theme roles and
// generic fallbacks, rather than choosing a local type style. Match the exact
// serializer expressions so additional substitutions remain audited.
function liveThemeSubstitution(file, node, rule) {
  if (file !== 'src/browser/live_theme.js') return false;
  const expressions = {
    'font-family': ['quoteFamily(asset ? "Herdr Live " + asset : role.family)', 'fallback', 'quoteFamily("Herdr Live " + asset)'],
    'font-size': ['role.sizeDip * theme.zoom'],
    'font-weight': ['role.weight', 'theme.faceWeightRange', 'theme.strongWeight'],
    'line-height': ['role.lineHeight'],
  };
  return expressions[rule]?.includes(node.getText()) ?? false;
}

// Win98 fits an existing central font setting to the current measured scale.
function layoutFontAdapter(file, node, source) {
  return file === 'defaults/mods/win98/kit.js'
    && node.getText() === 'l.font_size = font'
    && source.includes('const base = settings().font_defaults.win98GridSize;')
    && source.includes('const font = scale() === 2 ? want(base) : base;')
    && source.includes('const want = (n) => Math.round(n * k * 1000) / 1000;');
}

// retroText receives the Win98 pixel-scale adapter from its callers; it only
// scales values obtained from its central typography role.
function retroTextScaler(node, checker) {
  if (node.getSourceFile().fileName !== 'defaults/mods/win98/kit.js'
      || !ts.isIdentifier(node.expression) || node.expression.text !== 'u' || node.arguments.length !== 1
      || !['role.sizeDip', 'role.lineHeightDip'].includes(node.arguments[0].getText())) return false;
  const parameter = checker?.getSymbolAtLocation(node.expression)?.valueDeclaration;
  return !!parameter && ts.isParameter(parameter) && ts.isFunctionDeclaration(parameter.parent)
    && nameOf(parameter.parent.name) === 'retroText';
}

function parameterArguments(node, checker) {
  const parameter = checker?.getSymbolAtLocation(node)?.valueDeclaration;
  if (!parameter || !ts.isParameter(parameter) || !ts.isFunctionLike(parameter.parent)) return;
  const fn = parameter.parent;
  const index = fn.parameters.indexOf(parameter);
  const owner = fn.name ?? (ts.isVariableDeclaration(fn.parent) ? fn.parent.name : undefined);
  if (!owner || !ts.isIdentifier(owner)) return;
  const symbol = checker.getSymbolAtLocation(owner);
  const args = [];
  let unresolved = false;
  const visit = current => {
    if (ts.isIdentifier(current) && current !== owner && checker.getSymbolAtLocation(current) === symbol) {
      if (ts.isCallExpression(current.parent) && current.parent.expression === current && current.parent.arguments[index]) {
        args.push(current.parent.arguments[index]);
      } else unresolved = true;
    }
    ts.forEachChild(current, visit);
  };
  visit(node.getSourceFile());
  return !unresolved && args.length ? args : undefined;
}

function fontChoiceParameter(node, rule) {
  if (rule !== 'font-family' || node.text !== 'family' || node.getSourceFile().fileName !== 'defaults/frame/settings/main.js') return false;
  for (let parent = node.parent; parent; parent = parent.parent) {
    if (ts.isMethodDeclaration(parent) && ['fontButton', 'fontList'].includes(nameOf(parent.name))) return true;
  }
  return false;
}

function literals(node, rule, checker, trail = new Set(), strict = false) {
  if (!node) return [];
  if (trail.has(node)) return strict ? [node] : [];
  const find = value => literals(value, rule, checker, new Set(trail).add(node), strict);
  if (ts.isNumericLiteral(node) || ts.isStringLiteralLike(node)) return [node];
  if (ts.isIdentifier(node)) {
    const value = initializer(node, checker);
    if (value) return find(value);
    if (strict && fontChoiceParameter(node, rule)) return [];
    const args = strict && parameterArguments(node, checker);
    if (args) return args.flatMap(find);
    if (strict) return [node];
    return [];
  }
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
  if (ts.isCallExpression(node)) {
    const name = nameOf(node.expression);
    // These APIs return centrally resolved roles or measured dimensions; their
    // role names and measurement inputs are not typography choices.
    if (['typography', 'settings'].includes(name) && herdrImport(node.expression, checker, name)) return [];
    if (!strict && !lengthWrappers.has(name)) return [];
    const values = node.arguments.flatMap(find);
    const wrapper = (lengthWrappers.has(name) && herdrImport(node.expression, checker, name) && node.arguments.length > 0)
      || retroTextScaler(node, checker);
    return values.length || !strict || wrapper ? values : [node];
  }
  if (ts.isPropertyAccessExpression(node) || ts.isElementAccessExpression(node)) {
    // Follow call arguments behind a projection, without confusing a role key
    // or an object property name with a chosen typography literal.
    if (ts.isCallExpression(node.expression) || ts.isPropertyAccessExpression(node.expression)
        || ts.isElementAccessExpression(node.expression)) return find(node.expression);
    if (ts.isIdentifier(node.expression)) {
      if (herdrImport(node.expression, checker, 'uiText')) return [];
      const value = initializer(node.expression, checker);
      if (value && ts.isObjectLiteralExpression(value)) {
        const field = value.properties.find(property => nameOf(property.name) === memberOf(node));
        return field && ts.isPropertyAssignment(field) ? find(field.initializer) : strict ? [node] : [];
      }
      if (value && ts.isConditionalExpression(value)) {
        // Projecting a property from null throws before the style sink runs; it
        // cannot supply a typography value. Audit every non-null branch.
        const branches = [value.whenTrue, value.whenFalse].filter(branch => branch.kind !== K.NullKeyword);
        if (branches.length) return branches.flatMap(find);
      }
      if (value) return find(value);
      return strict ? [node] : [];
    }
    return strict ? [node] : [];
  }
  if (ts.isTemplateExpression(node)) {
    const staticText = node.head.text + node.templateSpans.map(span => span.literal.text).join('');
    if (rule === 'font-family' ? /[\p{L}\p{N}]/u.test(staticText) : /\d/.test(staticText)) return [node];
    return node.templateSpans.flatMap(span => find(span.expression));
  }
  // Unknown syntax cannot establish that the resulting style is a role or a
  // runtime measurement. Report the expression instead of silently passing it.
  return strict ? [node] : [];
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
    const suppressed = new Set();
    function collectSuppressions(node) {
      for (const comment of ts.getTrailingCommentRanges(source.text, node.end) ?? []) {
        if (comment.kind !== K.SingleLineCommentTrivia || !/^\/\/\s*typography-guard:\s*host-value\s+\S/.test(source.text.slice(comment.pos, comment.end))) continue;
        const { line } = source.getLineAndCharacterOfPosition(comment.pos);
        if (source.getLineAndCharacterOfPosition(node.end).line === line) suppressed.add(line + 1);
      }
      ts.forEachChild(node, collectSuppressions);
    }
    collectSuppressions(source);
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
      if (suppressed.has(line + 1)) return;
      const site = source.text.slice(start, endNode.end).replace(/\r?\n\s*/g, ' ');
      // Include resolved values so changing a const behind a grandfathered use still fails.
      const evidence = values.map(value => value.getText(source)).join(', ');
      violations.push({ file, line: line + 1, column: character + 1, rule, context: contextOf(startNode), site, evidence });
    }
    function check(rule, startNode, endNode, value, resolve = true, strict = false) {
      if (!rule) return;
      const values = literals(value, rule, resolve ? checker : undefined, new Set(), strict);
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
            check(rule, first, node, node.arguments[argIndex], true, true);
          }
        }
      } else if (ts.isPropertyAssignment(node)) {
        // LOOK_NUMBERS describes editable settings and validation bounds, not
        // a rendered style. Do not exempt nested properties or other objects.
        const owner = node.parent?.parent;
        const settingsSchema = file === 'defaults/frame/settings/main.js'
          && ts.isVariableDeclaration(owner) && nameOf(owner.name) === 'LOOK_NUMBERS'
          && ts.isObjectLiteralExpression(node.initializer);
        if (!settingsSchema) check(fieldRule(nameOf(node.name)), node.name, node, node.initializer, true, true);
      } else if (ts.isBinaryExpression(node) && node.operatorToken.kind === K.EqualsToken && memberOf(node.left)) {
        if (!layoutFontAdapter(file, node, source.text)) check(fieldRule(memberOf(node.left)), node.left, node, node.right, true, true);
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
        const css = scanCssDeclarations(input, spans.map(span => span.expression), (expr, rule) => liveThemeSubstitution(file, expr, rule) ? [] : literals(expr, rule, checker, new Set(), true));
        for (const finding of css) {
          const position = node.getStart(source) + 1 + finding.index;
          const { line, character } = source.getLineAndCharacterOfPosition(position);
          if (suppressed.has(line + 1)) continue;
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
