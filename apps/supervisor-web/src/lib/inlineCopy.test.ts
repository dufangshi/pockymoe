// @vitest-environment node
/**
 * Every user-visible string comes from an i18n catalogue (the shared UI's
 * `i18n/*.en.ts` and `*.zh-CN.ts`, or a Web catalogue module listed below),
 * never from a Chinese literal in a component or a
 * `locale === 'zh-CN' ? '…' : '…'` choice (CLAUDE.md, docs/ui-principles.md §13).
 * This walks the source with the TypeScript parser, so comments and regular
 * expressions (which match text, never show it) are not counted.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

const SRC = join(__dirname, '..');

/** Web catalogue modules: `[zh-CN, en]` pairs looked up by key. */
const CATALOGUES = ['lib/threadFilesI18n.ts', 'lib/gitI18n.ts', 'lib/registrationLinkI18n.ts', 'lib/worktreeI18n.ts', 'lib/environmentI18n.ts', 'lib/sharingDeviceI18n.ts', 'lib/upstreamI18n.ts', 'lib/preferencesI18n.ts', 'lib/templatesI18n.ts', 'lib/deviceSetupI18n.ts', 'lib/threadMenuI18n.ts', 'lib/tabSyncI18n.ts', 'components/git/pr/text.ts', 'components/git/pr/review/reviewText.ts'];

/** Files allowed to hold a Chinese literal, each with its reason. */
const CHINESE_ALLOWED: Record<string, string> = {
  ...Object.fromEntries(CATALOGUES.map(file => [file, 'an i18n catalogue'])),
  'components/upstreamPresets.ts': 'providers\' own product names, shown as the provider writes them',
  'lib/themePacks/testPack.ts': 'test fixture of a pack\'s own localized name',
  'devPreview/gitGraphFixtures.ts': 'development preview fixture, not shipped',
};

/** Files allowed to choose by locale, each with its reason. */
const LOCALE_CHOICE_ALLOWED: Record<string, string> = {
  ...Object.fromEntries(CATALOGUES.map(file => [file, 'an i18n catalogue'])),
  'lib/schedules/model.ts': 'picks an Intl weekday width for the day chips, not copy',
};

const CJK = /[\u3000-\u303f\u3400-\u4dbf\u4e00-\u9fff\uff00-\uffef]/;

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === 'node_modules' || entry.name === 'test' ? [] : sourceFiles(path);
    if (!/\.tsx?$/.test(entry.name) || /\.(test|spec)\.tsx?$/.test(entry.name) || entry.name.endsWith('.d.ts')) return [];
    return [path];
  });
}

function isLocaleTest(node: ts.Expression): boolean {
  const text = node.getText();
  return /(locale|Locale\(\))[\s\S]*(===|!==|startsWith\()\s*['"]zh/i.test(text) || /^!?\s*(zh|isZh|isChinese)$/.test(text.trim());
}

/** The Chinese literals and locale choices in one file's text. */
function scan(name: string, text: string) {
  const chinese: string[] = [];
  const localeChoices: string[] = [];
  const source = ts.createSourceFile(name, text, ts.ScriptTarget.Latest, true, name.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const at = (node: ts.Node) => `${name}:${source.getLineAndCharacterOfPosition(node.getStart()).line + 1}`;
  const visit = (node: ts.Node) => {
    if (!(name in CHINESE_ALLOWED) && (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node) || ts.isTemplateHead(node)
      || ts.isTemplateMiddle(node) || ts.isTemplateTail(node) || ts.isJsxText(node)) && CJK.test(node.text)) {
      chinese.push(`${at(node)} ${JSON.stringify(node.text.trim().slice(0, 40))}`);
    }
    if (!(name in LOCALE_CHOICE_ALLOWED) && ts.isConditionalExpression(node) && isLocaleTest(node.condition)) {
      localeChoices.push(`${at(node)} ${node.getText().slice(0, 60)}`);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return { chinese, localeChoices };
}

describe('inline copy', () => {
  const found = sourceFiles(SRC).map(file => scan(relative(SRC, file).split('\\').join('/'), readFileSync(file, 'utf8')));
  it('has no Chinese literal outside the i18n catalogues', () => {
    expect(found.length).toBeGreaterThan(200);
    expect(found.flatMap(file => file.chinese)).toEqual([]);
  });
  it('has no locale ternary choosing between strings', () => {
    expect(found.flatMap(file => file.localeChoices)).toEqual([]);
  });
  it('catches both kinds and skips comments and regular expressions', () => {
    const { chinese, localeChoices } = scan('fixture.tsx', "const a = <b title={zh ? '编辑' : 'Edit'}>从这里编辑</b>;\nconst c = getLocale() === 'zh-CN' ? `${n} 个` : 'y';\nconst d = /允许/; // 注释\n");
    expect(chinese).toEqual(['fixture.tsx:1 "编辑"', 'fixture.tsx:1 "从这里编辑"', 'fixture.tsx:2 "个"']);
    expect(localeChoices.map(entry => entry.split(' ')[0])).toEqual(['fixture.tsx:1', 'fixture.tsx:2']);
  });
});
