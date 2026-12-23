import { readdirSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

const REPO_ROOT = resolve(import.meta.dirname, '../../../..');
const CSS_ROOTS = ['apps/supervisor-web/src', 'pockymoe-thread-ui/packages/thread-ui/src', 'themes'];
const VISUAL_INPUT_PROPS = /(?:^|[;{\s])(?:background(?:-[a-z-]+)?|border(?:-(?:width|style|color|top|right|bottom|left|inline|block|image))?|padding(?:-[a-z-]+)?|(?:-(?:webkit|moz)-)?appearance|width|height|min-height)\s*:/i;

function splitTopLevel(input: string, separator: string): string[] {
  const parts: string[] = [];
  let depthParen = 0;
  let depthBracket = 0;
  let quote: string | null = null;
  let start = 0;
  for (let i = 0; i < input.length; i++) {
    const ch = input[i];
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(') depthParen++;
    else if (ch === ')') depthParen = Math.max(0, depthParen - 1);
    else if (ch === '[') depthBracket++;
    else if (ch === ']') depthBracket = Math.max(0, depthBracket - 1);
    else if (depthParen === 0 && depthBracket === 0 && ch === separator) {
      parts.push(input.slice(start, i));
      start = i + 1;
    }
  }
  parts.push(input.slice(start));
  return parts;
}

function lastCompound(selector: string): string {
  let depthParen = 0;
  let depthBracket = 0;
  let quote: string | null = null;
  let splitAt = -1;
  const trimmed = selector.trim();
  for (let i = 0; i < trimmed.length; i++) {
    const ch = trimmed[i]!;
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(') depthParen++;
    else if (ch === ')') depthParen = Math.max(0, depthParen - 1);
    else if (ch === '[') depthBracket++;
    else if (ch === ']') depthBracket = Math.max(0, depthBracket - 1);
    else if (depthParen === 0 && depthBracket === 0 && /[\s>+~]/.test(ch)) {
      splitAt = i;
    }
  }
  return trimmed.slice(splitAt + 1);
}

function stripTopLevelPseudoFns(compound: string): string {
  // Remove contents of :not(...), :has(...), :is(...), :where(...) so inner tokens
  // are inspected separately rather than confusing the subject element check.
  let out = '';
  let i = 0;
  while (i < compound.length) {
    if (compound[i] === '(') {
      let depth = 1;
      let quote: string | null = null;
      i++;
      while (i < compound.length && depth > 0) {
        const ch = compound[i];
        if (quote) {
          if (ch === '\\') i++;
          else if (ch === quote) quote = null;
        } else if (ch === '"' || ch === "'") quote = ch;
        else if (ch === '(') depth++;
        else if (ch === ')') depth--;
        i++;
      }
      out += '()';
    } else {
      out += compound[i];
      i++;
    }
  }
  return out;
}

function extractPseudoArgs(compound: string, names: string[]): string[] {
  const results: string[] = [];
  const regex = new RegExp(`:(?:${names.join('|')})\\(`, 'gi');
  let match: RegExpExecArray | null;
  while ((match = regex.exec(compound)) !== null) {
    let i = match.index + match[0].length;
    let depth = 1;
    let quote: string | null = null;
    const start = i;
    while (i < compound.length && depth > 0) {
      const ch = compound[i];
      if (quote) {
        if (ch === '\\') i++;
        else if (ch === quote) quote = null;
      } else if (ch === '"' || ch === "'") quote = ch;
      else if (ch === '(') depth++;
      else if (ch === ')') depth--;
      i++;
    }
    results.push(compound.slice(start, i - 1));
  }
  return results;
}

function compoundExcludesCheckboxAndRadio(compound: string): boolean {
  // Explicitly typed input (e.g. input[type='checkbox'], input[type='text']) outside :not().
  const outer = stripTopLevelPseudoFns(compound);
  if (/\[type\s*=/i.test(outer)) return true;

  // :is(...) / :where(...) where every alternative is either an explicit [type=...] or :not([type]).
  for (const args of extractPseudoArgs(compound, ['is', 'where'])) {
    const branches = splitTopLevel(args, ',').map(b => b.trim()).filter(Boolean);
    if (branches.length > 0 && branches.every(b => /\[type\s*=/i.test(stripTopLevelPseudoFns(b)) || /:not\(\s*\[type\]\s*\)/i.test(b))) {
      return true;
    }
  }

  // :not(...) exclusions covering both checkbox and radio.
  const notArgs = extractPseudoArgs(compound, ['not']).join(',');
  const excludesCheckbox = /\[type\s*=\s*['"]?checkbox['"]?\s*\]/i.test(notArgs);
  const excludesRadio = /\[type\s*=\s*['"]?radio['"]?\s*\]/i.test(notArgs);
  return excludesCheckbox && excludesRadio;
}

function isBareInputSubject(compound: string): boolean {
  const trimmed = compound.trim();
  if (!trimmed) return false;
  // Pseudo-elements like ::placeholder or ::-webkit-search-cancel-button do not clobber checkbox/radio boxes.
  if (/::(?:placeholder|-webkit-|-moz-)/i.test(stripTopLevelPseudoFns(trimmed))) return false;

  // If the compound starts with :is(...) or :where(...), inspect each branch as a subject candidate.
  if (/^:(?:is|where)\(/i.test(trimmed)) {
    const args = extractPseudoArgs(trimmed, ['is', 'where'])[0] ?? '';
    const suffix = trimmed.slice(trimmed.indexOf('(') + args.length + 2);
    return splitTopLevel(args, ',').some(branch => isBareInputSubject(`${lastCompound(branch)}${suffix}`));
  }

  const outer = stripTopLevelPseudoFns(trimmed);
  if (!/^input(?![\w-])/i.test(outer)) return false;
  return !compoundExcludesCheckboxAndRadio(trimmed);
}

export function bareInputRules(source: string): Array<{ line: number; selector: string }> {
  // Replace comments with newlines/spaces so line numbers stay accurate.
  const css = source.replace(/\/\*[\s\S]*?\*\//g, match => match.replace(/[^\n]/g, ' '));
  const violations: Array<{ line: number; selector: string }> = [];
  const stack: Array<{ prelude: string; line: number; isAt: boolean; bodyStart: number; hasNested: boolean }> = [];

  let i = 0;
  let tokenStart = 0;
  let quote: string | null = null;
  const lineAt = (offset: number) => css.slice(0, offset).split('\n').length;

  while (i < css.length) {
    const ch = css[i];
    if (quote) {
      if (ch === '\\') i++;
      else if (ch === quote) quote = null;
      i++;
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; i++; continue; }
    if (ch === '{') {
      const prelude = css.slice(tokenStart, i).trim();
      const firstNonSpace = tokenStart + (css.slice(tokenStart, i).match(/^\s*/)?.[0].length ?? 0);
      const top = stack[stack.length - 1];
      if (top) top.hasNested = true;
      stack.push({ prelude, line: lineAt(firstNonSpace), isAt: prelude.startsWith('@'), bodyStart: i + 1, hasNested: false });
      tokenStart = i + 1;
    } else if (ch === '}') {
      const frame = stack.pop();
      if (frame && !frame.isAt && !frame.hasNested) {
        const body = css.slice(frame.bodyStart, i);
        if (VISUAL_INPUT_PROPS.test(body)) {
          for (const rawSelector of splitTopLevel(frame.prelude, ',')) {
            const selector = rawSelector.trim().replace(/\s+/g, ' ');
            if (selector && isBareInputSubject(lastCompound(selector))) {
              violations.push({ line: frame.line, selector });
            }
          }
        }
      }
      tokenStart = i + 1;
    } else if (ch === ';') {
      const top = stack[stack.length - 1];
      if (!top || top.isAt) {
        tokenStart = i + 1;
      }
    }
    i++;
  }
  return violations;
}

function cssFiles(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true }).flatMap(entry => {
    const full = join(directory, entry.name);
    return entry.isDirectory() ? cssFiles(full) : full.endsWith('.css') ? [full] : [];
  });
}

function oklchToSrgbHex(l: number, c: number, hDeg: number): [number, number, number] {
  const h = (hDeg * Math.PI) / 180;
  const a = c * Math.cos(h);
  const b = c * Math.sin(h);
  const l_ = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m_ = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s_ = (l - 0.0894841775 * a - 1.2914855480 * b) ** 3;
  const lin = [
    +4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
    -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
    -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
  ];
  return lin.map(v => {
    const clamped = Math.min(1, Math.max(0, v));
    const gamma = clamped <= 0.0031308 ? 12.92 * clamped : 1.055 * clamped ** (1 / 2.4) - 0.055;
    return Math.round(gamma * 255);
  }) as [number, number, number];
}

function parseColorRgb(raw: string): [number, number, number] {
  const value = raw.trim();
  const hex3 = value.match(/^#([0-9a-f]{3})$/i);
  if (hex3?.[1]) {
    const [r = 0, g = 0, b = 0] = hex3[1].split('').map(ch => parseInt(ch + ch, 16));
    return [r, g, b];
  }
  const hex6 = value.match(/^#([0-9a-f]{6})$/i);
  if (hex6?.[1]) {
    const n = parseInt(hex6[1], 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  const oklch = value.match(/^oklch\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*\)$/i);
  if (oklch) return oklchToSrgbHex(Number(oklch[1]), Number(oklch[2]), Number(oklch[3]));
  throw new Error(`Unsupported theme color token format: ${value}`);
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const [lr = 0, lg = 0, lb = 0] = [r, g, b].map(channel => {
    const s = channel / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
}

function contrastRatio(colorA: string, colorB: string): number {
  const la = relativeLuminance(parseColorRgb(colorA));
  const lb = relativeLuminance(parseColorRgb(colorB));
  return (Math.max(la, lb) + 0.05) / (Math.min(la, lb) + 0.05);
}

function readBlockTokens(css: string, selectorMatch: RegExp): Record<string, string> {
  const stripped = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const tokens: Record<string, string> = {};
  for (const match of stripped.matchAll(/([^{}]+)\{([^{}]+)\}/g)) {
    const selector = match[1]?.trim();
    const body = match[2];
    if (!selector || !body || !selectorMatch.test(selector)) continue;
    for (const decl of body.matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
      if (decl[1] && decl[2]) tokens[decl[1]] = decl[2].trim();
    }
  }
  return tokens;
}

function resolveToken(tokens: Record<string, string>, name: string): string {
  let value = tokens[name];
  for (let depth = 0; depth < 6 && value?.startsWith('var('); depth++) {
    const ref = value.match(/^var\(\s*(--[a-z0-9-]+)/i)?.[1];
    if (!ref || !(ref in tokens)) break;
    value = tokens[ref];
  }
  if (!value) throw new Error(`Missing token ${name}`);
  return value;
}

function nativeSelects(source: string, filename = 'control.tsx') {
  const ast = ts.createSourceFile(filename, source, ts.ScriptTarget.Latest, true);
  const found: number[] = [];
  function visit(node: ts.Node) {
    const jsx = (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) && node.tagName.getText(ast) === 'select';
    const call = ts.isCallExpression(node) && node.arguments[0] && ts.isStringLiteral(node.arguments[0]) && node.arguments[0].text === 'select' &&
      (ts.isIdentifier(node.expression) ? node.expression.text === 'createElement' : ts.isPropertyAccessExpression(node.expression) && node.expression.name.text === 'createElement');
    if (jsx || call) found.push(ast.getLineAndCharacterOfPosition(node.getStart(ast)).line + 1);
    ts.forEachChild(node, visit);
  }
  visit(ast); return found;
}
it('recognizes native select creation without mistaking comments or custom components for controls', () => {
  expect(nativeSelects('<select><option>A</option></select>; document.createElement("select"); React.createElement("select");')).toEqual([1, 1, 1]);
  expect(nativeSelects('// <select>\n<Select options={options} onValueChange={choose} />; const example = "<select>";')).toEqual([]);
});
it('keeps Web and shared UI on the shared Select rather than native select controls', () => {
  const violations: string[] = [];
  for (const root of [resolve('src'), resolve('../../pockymoe-thread-ui/packages/thread-ui/src')]) {
    function scan(dir: string) {
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const path = join(dir, entry.name);
        if (entry.isDirectory()) scan(path);
        else if (/\.tsx?$/.test(path) && !/\.(?:test|spec)\./.test(path)) {
          for (const line of nativeSelects(readFileSync(path, 'utf8'), path)) violations.push(`${relative(root, path)}:${line}`);
        }
      }
    }
    scan(root);
  }
  expect(violations).toEqual([]);
});

describe('bare input CSS rules never clobber shared checkbox/radio appearance', () => {
  it('flags bare input rules including the original pr.css regression', () => {
    const oldPrCss = `
      .pr-panel button, .pr-panel input, .pr-panel textarea { border: 1px solid var(--theme-border); padding: 7px 9px; background: var(--theme-bg); min-height: 36px; }
      .pr-panel input, .pr-panel textarea { width: 100%; }
      .pr-checkbox input { width: auto; min-height: auto; }
      .card input.field { background: red; }
      .partial input:not([type='checkbox']) { border: 1px solid red; }
      .grouped :is(input, textarea) { border-color: gray; }
    `;
    expect(bareInputRules(oldPrCss).map(v => v.selector)).toEqual([
      '.pr-panel input',
      '.pr-panel input',
      '.pr-checkbox input',
      '.card input.field',
      ".partial input:not([type='checkbox'])",
      '.grouped :is(input, textarea)',
    ]);
  });

  it('allows explicitly typed inputs, rules excluding checkbox+radio, and non-visual rules', () => {
    const safeCss = `
      .pr-panel input:not([type='checkbox']):not([type='radio']) { border: 1px solid var(--theme-border); padding: 7px 9px; background: var(--theme-bg); min-height: 36px; }
      .settings input:is([type='text'], [type='password'], :not([type])) { background: var(--theme-panel); }
      .check input[type='checkbox'] { width: 16px; height: 16px; }
      .choice input[type='radio'] { width: 18px; height: 18px; }
      .focus input:focus-visible { outline: 2px solid var(--theme-accent-solid); }
      .hint input::placeholder { color: var(--theme-fg-muted); }
      .size input { font-size: 13px; }
    `;
    expect(bareInputRules(safeCss)).toEqual([]);
  });

  it.each(CSS_ROOTS)('%s excludes checkboxes and radios from bare input visual rules', directory => {
    const violations = cssFiles(join(REPO_ROOT, directory)).flatMap(file =>
      bareInputRules(readFileSync(file, 'utf8')).map(v => `${relative(REPO_ROOT, file)}:${v.line}: ${v.selector}`),
    );
    expect(violations).toEqual([]);
  });
});

describe('checkbox, radio and switch contrast across every theme and color mode (>= 3:1 WCAG UI)', () => {
  const matterCss = readFileSync(join(REPO_ROOT, 'apps/supervisor-web/src/matter-theme.css'), 'utf8');
  const plumTokensCss = readFileSync(join(REPO_ROOT, 'themes/plum-pocket/styles/tokens.css'), 'utf8');
  const plumControlsCss = readFileSync(join(REPO_ROOT, 'themes/plum-pocket/styles/controls.css'), 'utf8');
  const studioCss = readFileSync(join(REPO_ROOT, 'themes/studio/styles/tokens.css'), 'utf8');
  const terminalCss = readFileSync(join(REPO_ROOT, 'themes/terminal/styles/tokens.css'), 'utf8');

  const classicDark = readBlockTokens(matterCss, /^:root:root:root$/);
  const classicLight = { ...classicDark, ...readBlockTokens(matterCss, /^:root:root:root\[data-theme-effective='light'\]$/) };

  const plumDark = {
    ...readBlockTokens(plumTokensCss, /^:root:root:theme$/),
    ...readBlockTokens(plumControlsCss, /^:theme$/),
    ...readBlockTokens(plumControlsCss, /^:theme\[data-theme-effective='dark'\]$/),
  };
  const plumLight = {
    ...readBlockTokens(plumTokensCss, /^:root:root:theme$/),
    ...readBlockTokens(plumTokensCss, /^:root:root:theme\[data-theme-effective='light'\]$/),
    ...readBlockTokens(plumControlsCss, /^:theme$/),
  };

  const studioDark = readBlockTokens(studioCss, /^:root:root:theme$/);
  const studioLight = { ...studioDark, ...readBlockTokens(studioCss, /^:root:root:theme\[data-theme-effective='light'\]$/) };
  const terminalDark = readBlockTokens(terminalCss, /^:root:root:theme$/);
  const terminalLight = { ...terminalDark, ...readBlockTokens(terminalCss, /^:root:root:theme\[data-theme-effective='light'\]$/) };

  const palettes = [
    { name: 'Classic light', tokens: classicLight, checkedToken: '--theme-accent-solid', fgToken: '--theme-accent-solid-fg' },
    { name: 'Classic dark', tokens: classicDark, checkedToken: '--theme-accent-solid', fgToken: '--theme-accent-solid-fg' },
    { name: 'Plum Pocket light', tokens: plumLight, checkedToken: '--plum-control-checked', fgToken: '--plum-control-checked-fg' },
    { name: 'Plum Pocket dark', tokens: plumDark, checkedToken: '--plum-control-checked', fgToken: '--plum-control-checked-fg' },
    { name: 'Studio light', tokens: studioLight, checkedToken: '--theme-accent-solid', fgToken: '--theme-accent-solid-fg' },
    { name: 'Studio dark', tokens: studioDark, checkedToken: '--theme-accent-solid', fgToken: '--theme-accent-solid-fg' },
    { name: 'Terminal light', tokens: terminalLight, checkedToken: '--theme-accent-solid', fgToken: '--theme-accent-solid-fg' },
    { name: 'Terminal dark', tokens: terminalDark, checkedToken: '--theme-accent-solid', fgToken: '--theme-accent-solid-fg' },
  ];

  it.each(palettes)('$name checked fill, mark and unchecked border all meet >= 3:1', ({ tokens, checkedToken, fgToken }) => {
    const checked = resolveToken(tokens, checkedToken);
    const mark = resolveToken(tokens, fgToken);
    const border = resolveToken(tokens, '--theme-border-contrast');
    const surfaces = [
      resolveToken(tokens, '--theme-panel'),
      resolveToken(tokens, '--app-bg'),
      resolveToken(tokens, '--theme-surface'),
    ];
    for (const surface of surfaces) {
      expect(contrastRatio(checked, surface)).toBeGreaterThanOrEqual(3);
      expect(contrastRatio(border, surface)).toBeGreaterThanOrEqual(3);
    }
    expect(contrastRatio(checked, mark)).toBeGreaterThanOrEqual(3);
  });
});
