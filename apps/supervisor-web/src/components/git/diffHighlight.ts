import {
  getGraphChatHighlighter,
  grammarForLanguage,
  syntaxThemeFor,
  type HighlighterCore,
} from '@pockymoe/thread-ui';
import type { PatchFile, PatchLine } from './patch';

/** Single syntax-highlighted span inside a diff line (after the leading +/-/space sign). */
export interface DiffTokenSpan {
  content: string;
  color?: string | undefined;
  fontStyle?: number | undefined;
}

/** Highlighted tokens keyed by the line's index inside `PatchFile.lines`. */
export type DiffLineTokens = Map<number, DiffTokenSpan[]>;

export interface DiffHighlightLimits {
  maxLines: number;
  maxChars: number;
  maxLineLength: number;
}

export const DEFAULT_DIFF_HIGHLIGHT_LIMITS: DiffHighlightLimits = {
  maxLines: 800,
  maxChars: 80_000,
  maxLineLength: 2_000,
};

export type DiffHighlightEligibility =
  | { eligible: true; lang: string }
  | { eligible: false; reason: 'binary' | 'unsupported' | 'tooLarge' };

/** Map a repository file path to a Shiki grammar supported by the shared highlighter. */
export function diffLanguageForPath(path: string): string | null {
  const normalized = path.replace(/\\/g, '/');
  const base = normalized.slice(normalized.lastIndexOf('/') + 1);
  const dot = base.lastIndexOf('.');
  if (dot <= 0 || dot === base.length - 1) return null;
  const ext = base.slice(dot + 1).toLowerCase();
  return grammarForLanguage(ext);
}

/** Check whether a file in a patch should be syntax-highlighted or skipped. */
export function checkDiffHighlightEligibility(
  file: PatchFile,
  limits: DiffHighlightLimits = DEFAULT_DIFF_HIGHLIGHT_LIMITS,
): DiffHighlightEligibility {
  if (file.binary) return { eligible: false, reason: 'binary' };
  const lang = diffLanguageForPath(file.path);
  if (!lang) return { eligible: false, reason: 'unsupported' };
  let codeLines = 0;
  let totalChars = 0;
  for (const line of file.lines) {
    if (line.kind === 'add' || line.kind === 'del' || line.kind === 'ctx') {
      codeLines += 1;
      totalChars += Math.max(0, line.text.length - 1);
      if (codeLines > limits.maxLines || totalChars > limits.maxChars) {
        return { eligible: false, reason: 'tooLarge' };
      }
    }
  }
  return { eligible: true, lang };
}

export interface HunkSideLine {
  fileIndex: number;
  kind: 'ctx' | 'del' | 'add';
  code: string;
  skipped: boolean;
}

export interface DiffHunkSides {
  oldLines: HunkSideLine[];
  newLines: HunkSideLine[];
}

/**
 * Split a file's patch lines into hunks, separating the old side (`ctx` + `del`)
 * and the new side (`ctx` + `add`) so multi-line constructs (block comments,
 * template literals, docstrings, fenced Markdown blocks) preserve grammar state
 * independently on each side without deleted lines corrupting added lines.
 */
export function splitHunkSides(
  lines: readonly PatchLine[],
  maxLineLength = DEFAULT_DIFF_HIGHLIGHT_LIMITS.maxLineLength,
): DiffHunkSides[] {
  const hunks: DiffHunkSides[] = [];
  let current: DiffHunkSides | null = null;

  const ensureCurrent = () => {
    if (!current) {
      current = { oldLines: [], newLines: [] };
      hunks.push(current);
    }
    return current;
  };

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index]!;
    if (line.kind === 'hunk') {
      current = { oldLines: [], newLines: [] };
      hunks.push(current);
      continue;
    }
    if (line.kind !== 'ctx' && line.kind !== 'del' && line.kind !== 'add') continue;
    const rawCode = line.text.length > 0 ? line.text.slice(1) : '';
    const skipped = rawCode.length > maxLineLength;
    const entry: HunkSideLine = {
      fileIndex: index,
      kind: line.kind,
      code: skipped ? '' : rawCode,
      skipped,
    };
    const bucket = ensureCurrent();
    if (line.kind === 'del') {
      bucket.oldLines.push(entry);
    } else if (line.kind === 'add') {
      bucket.newLines.push(entry);
    } else {
      bucket.oldLines.push(entry);
      bucket.newLines.push(entry);
    }
  }

  return hunks.filter(hunk => hunk.oldLines.length > 0 || hunk.newLines.length > 0);
}

const tokenCache = new Map<string, DiffLineTokens>();
const MAX_CACHE = 64;

function cacheKeyFor(file: PatchFile, lang: string, theme: string): string {
  // Include path, lang, theme, line count and a fast hash of line contents.
  let hash = 2166136261;
  for (const line of file.lines) {
    for (let i = 0; i < line.text.length; i += 1) {
      hash ^= line.text.charCodeAt(i);
      hash = Math.imul(hash, 16777619);
    }
    hash ^= 10;
    hash = Math.imul(hash, 16777619);
  }
  return `${theme}\0${lang}\0${file.path}\0${file.lines.length}\0${hash >>> 0}`;
}

function toSpans(tokens: readonly { content: string; color?: string; fontStyle?: number }[] | undefined): DiffTokenSpan[] {
  if (!tokens || tokens.length === 0) return [];
  return tokens.map(token => ({
    content: token.content,
    ...(token.color ? { color: token.color } : {}),
    ...(token.fontStyle ? { fontStyle: token.fontStyle } : {}),
  }));
}

/**
 * Tokenize a single `PatchFile` per hunk using an already-loaded Shiki highlighter.
 * Returns a map from `PatchFile.lines` index to syntax token spans.
 */
export function highlightPatchFile(
  highlighter: HighlighterCore,
  file: PatchFile,
  lang: string,
  theme: string,
  limits: DiffHighlightLimits = DEFAULT_DIFF_HIGHLIGHT_LIMITS,
): DiffLineTokens {
  const key = cacheKeyFor(file, lang, theme);
  const cached = tokenCache.get(key);
  if (cached) {
    tokenCache.delete(key);
    tokenCache.set(key, cached);
    return cached;
  }

  const loaded = highlighter.getLoadedLanguages();
  const effectiveLang = loaded.includes(lang) ? lang : 'text';
  const result: DiffLineTokens = new Map();
  const hunks = splitHunkSides(file.lines, limits.maxLineLength);

  const tokenizeSide = (sideLines: readonly HunkSideLine[], accept: (entry: HunkSideLine) => boolean) => {
    if (sideLines.length === 0) return;
    const code = sideLines.map(entry => entry.code).join('\n');
    let tokenized: ReturnType<HighlighterCore['codeToTokens']>['tokens'];
    try {
      tokenized = highlighter.codeToTokens(code, { lang: effectiveLang, theme }).tokens;
    } catch {
      return;
    }
    for (let i = 0; i < sideLines.length; i += 1) {
      const entry = sideLines[i]!;
      if (entry.skipped || !accept(entry)) continue;
      result.set(entry.fileIndex, toSpans(tokenized[i]));
    }
  };

  for (const hunk of hunks) {
    const hasDel = hunk.oldLines.some(entry => entry.kind === 'del');
    const hasNew = hunk.newLines.length > 0;
    if (hasDel) {
      tokenizeSide(hunk.oldLines, entry => entry.kind === 'del' || !hasNew);
    }
    if (hasNew) {
      tokenizeSide(hunk.newLines, () => true);
    } else if (!hasDel) {
      tokenizeSide(hunk.oldLines, () => true);
    }
  }

  tokenCache.set(key, result);
  if (tokenCache.size > MAX_CACHE) {
    const oldest = tokenCache.keys().next().value;
    if (oldest !== undefined) tokenCache.delete(oldest);
  }
  return result;
}

export function clearDiffHighlightCache() {
  tokenCache.clear();
}

export { getGraphChatHighlighter, syntaxThemeFor };
