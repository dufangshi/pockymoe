import { describe, expect, it } from 'vitest';
import { CSS_VARIABLES_SYNTAX_THEME } from '@pockymoe/thread-ui';
import {
  checkDiffHighlightEligibility,
  clearDiffHighlightCache,
  diffLanguageForPath,
  getGraphChatHighlighter,
  highlightPatchFile,
  splitHunkSides,
  syntaxThemeFor,
} from './diffHighlight';
import { parsePatch } from './patch';

describe('diffHighlight', () => {
  it('resolves supported languages from file extensions and ignores extensionless files', () => {
    expect(diffLanguageForPath('src/app.ts')).toBe('typescript');
    expect(diffLanguageForPath('src/App.tsx')).toBe('tsx');
    expect(diffLanguageForPath('crates/runtime/src/main.rs')).toBe('rust');
    expect(diffLanguageForPath('scripts/check.py')).toBe('python');
    expect(diffLanguageForPath('styles/git.css')).toBe('css');
    expect(diffLanguageForPath('docs/README.md')).toBe('markdown');
    expect(diffLanguageForPath('Cargo.toml')).toBe('toml');
    expect(diffLanguageForPath('Makefile')).toBeNull();
    expect(diffLanguageForPath('.gitignore')).toBeNull();
    expect(diffLanguageForPath('assets/icon.png')).toBeNull();
  });

  it('splits hunks into old and new sides so multi-line state does not leak across del and add lines', () => {
    const patch = [
      'diff --git a/src/sample.ts b/src/sample.ts',
      '--- a/src/sample.ts',
      '+++ b/src/sample.ts',
      '@@ -1,4 +1,5 @@',
      ' /* multi-line comment start',
      '- * old end */',
      '+ * still inside comment',
      '+ * new end */',
      ' export const value = 42;',
      '',
    ].join('\n');
    const file = parsePatch(patch).files[0]!;
    const hunks = splitHunkSides(file.lines);
    expect(hunks).toHaveLength(1);
    expect(hunks[0]!.oldLines.map(l => l.code)).toEqual([
      '/* multi-line comment start',
      ' * old end */',
      'export const value = 42;',
    ]);
    expect(hunks[0]!.newLines.map(l => l.code)).toEqual([
      '/* multi-line comment start',
      ' * still inside comment',
      ' * new end */',
      'export const value = 42;',
    ]);
  });

  it('highlights TS, Rust, Python, CSS, and Markdown diffs with correct per-hunk multi-line state', async () => {
    clearDiffHighlightCache();
    const highlighter = await getGraphChatHighlighter(['typescript', 'rust', 'python', 'css', 'markdown']);

    const tsPatch = [
      'diff --git a/src/demo.ts b/src/demo.ts',
      '--- a/src/demo.ts',
      '+++ b/src/demo.ts',
      '@@ -1,4 +1,5 @@',
      ' /* block comment',
      '- * closed in old */',
      '+ * stays comment in new',
      '+ * closed in new */',
      ' export const count: number = 42;',
      '',
    ].join('\n');
    const tsFile = parsePatch(tsPatch).files[0]!;
    const darkTokens = highlightPatchFile(highlighter, tsFile, 'typescript', syntaxThemeFor(true, false));

    // Line 1: " /* block comment", Line 2: "- * closed in old */",
    // Line 3: "+ * stays comment in new", Line 5: " export const count: number = 42;"
    const commentStartColor = darkTokens.get(1)?.[0]?.color;
    const oldEndColor = darkTokens.get(2)?.[0]?.color;
    const newMiddleColor = darkTokens.get(3)?.[0]?.color;
    const exportKeywordColor = darkTokens.get(5)?.find(tok => tok.content.trim() === 'export')?.color;

    expect(commentStartColor).toBeTruthy();
    expect(oldEndColor).toBe(commentStartColor);
    // Deleted closing `*/` must NOT end the comment for the added line!
    expect(newMiddleColor).toBe(commentStartColor);
    expect(exportKeywordColor).toBeTruthy();
    expect(exportKeywordColor).not.toBe(commentStartColor);

    // Every highlighted line concatenates back to the exact diff code without sign.
    for (let i = 0; i < tsFile.lines.length; i += 1) {
      const line = tsFile.lines[i]!;
      if (line.kind === 'ctx' || line.kind === 'add' || line.kind === 'del') {
        const joined = (darkTokens.get(i) ?? []).map(tok => tok.content).join('');
        expect(joined).toBe(line.text.slice(1));
      }
    }

    // CSS-variables theme emits `--shiki-token-*` variables for theme packs (Plum Pocket).
    const cssVarTokens = highlightPatchFile(highlighter, tsFile, 'typescript', CSS_VARIABLES_SYNTAX_THEME);
    const cssVarExportColor = cssVarTokens.get(5)?.find(tok => tok.content.trim() === 'export')?.color;
    expect(cssVarExportColor).toMatch(/var\(--shiki-/);

    // Light theme works across Rust, Python, CSS, and Markdown.
    const samples: [string, string, string][] = [
      ['src/lib.rs', 'rust', '+pub fn parse(input: &str) -> bool { true }'],
      ['scripts/tool.py', 'python', '+def compute(value: int) -> str:'],
      ['styles/app.css', 'css', '+.panel { color: var(--theme-fg); }'],
      ['docs/guide.md', 'markdown', '+## Heading with `code`'],
    ];
    for (const [filePath, lang, line] of samples) {
      const parsed = parsePatch(`diff --git a/${filePath} b/${filePath}\n--- a/${filePath}\n+++ b/${filePath}\n@@ -0,0 +1 @@\n${line}\n`).files[0]!;
      const lightTokens = highlightPatchFile(highlighter, parsed, lang, syntaxThemeFor(false, false));
      const spans = lightTokens.get(1);
      expect(spans && spans.length > 0).toBe(true);
      expect(spans!.map(s => s.content).join('')).toBe(line.slice(1));
    }
  });

  it('skips files over the configured size limit with a tooLarge reason', () => {
    const manyLines = Array.from({ length: 12 }, (_, i) => `+const x${i} = ${i};`).join('\n');
    const file = parsePatch(`diff --git a/src/big.ts b/src/big.ts\n--- /dev/null\n+++ b/src/big.ts\n@@ -0,0 +1,12 @@\n${manyLines}\n`).files[0]!;
    expect(checkDiffHighlightEligibility(file, { maxLines: 10, maxChars: 80_000, maxLineLength: 2_000 })).toEqual({
      eligible: false,
      reason: 'tooLarge',
    });
    expect(checkDiffHighlightEligibility(file, { maxLines: 100, maxChars: 50, maxLineLength: 2_000 })).toEqual({
      eligible: false,
      reason: 'tooLarge',
    });
    expect(checkDiffHighlightEligibility(file, { maxLines: 100, maxChars: 80_000, maxLineLength: 2_000 })).toEqual({
      eligible: true,
      lang: 'typescript',
    });
  });
});
