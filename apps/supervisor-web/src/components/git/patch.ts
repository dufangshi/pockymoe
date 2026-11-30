/** A unified or combined (`diff --cc`) diff split into files and classified
    lines for display. Regular unified text stays unchanged; combined conflict
    diffs also extract structured conflict blocks so they render as current vs.
    incoming cards rather than green additions. */
export type PatchLineKind = 'add' | 'del' | 'ctx' | 'hunk' | 'note' | 'meta';
export interface PatchLine { kind: PatchLineKind; text: string }

export interface ConflictBlock {
  index: number;
  currentLabel: string;
  incomingLabel: string;
  baseLabel?: string | undefined;
  currentLines: string[];
  baseLines?: string[] | undefined;
  incomingLines: string[];
  contextBefore: string[];
  contextAfter: string[];
}

export interface PatchFile {
  path: string;
  oldPath?: string | undefined;
  additions: number;
  deletions: number;
  binary: boolean;
  created: boolean;
  removed: boolean;
  combined?: boolean | undefined;
  conflictBlocks?: ConflictBlock[] | undefined;
  lines: PatchLine[];
}

export interface ParsedPatch { preamble: PatchLine[]; files: PatchFile[] }

/** Git's quoted paths contain C escapes, including octal UTF-8 bytes. Decode
    only path metadata; the patch itself must remain exactly as received. */
function unquote(value: string) {
  if (!value.startsWith('"') || !value.endsWith('"')) return value;
  const escapes: Record<string, number> = { a: 7, b: 8, f: 12, n: 10, r: 13, t: 9, v: 11, '"': 34, '\\': 92 };
  const encoder = new TextEncoder();
  const bytes: number[] = [];
  for (const token of value.slice(1, -1).matchAll(/\\([0-7]{1,3}|[abfnrtv"\\])|[^\\]+|\\/gu)) {
    const escaped = token[1];
    if (escaped) bytes.push(/^[0-7]/.test(escaped) ? parseInt(escaped, 8) : escapes[escaped]!);
    else bytes.push(...encoder.encode(token[0]));
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}
const strip = (value: string) => unquote(value.trim()).replace(/^[ab]\//, '');

// Git's extended header lines that the file heading shows in words.
const META = /^(new file mode|deleted file mode|similarity index|dissimilarity index|rename from|rename to|copy from|copy to|Binary files |GIT binary patch|mode |index )/;

function headerPath(line: string) {
  // Retain the quotes until decoding, including for binary/rename-only patches
  // without +++ headers. Text patches can refine the destination from +++.
  const match = /^diff --git ("(?:\\.|[^"\\])*"|a\/.+?) ("(?:\\.|[^"\\])*"|b\/.+)$/.exec(line);
  return match ? { oldPath: strip(match[1]!), path: strip(match[2]!) } : null;
}

function combinedHeaderPath(line: string): string | null {
  const match = /^diff --(?:cc|combined) ("(?:\\.|[^"\\])*"|.+)$/.exec(line);
  return match ? strip(match[1]!) : null;
}

function extractConflictBlocks(rawLines: readonly { raw: string; stripped: string }[]): ConflictBlock[] {
  const blocks: ConflictBlock[] = [];
  let state: null | {
    phase: 'current' | 'base' | 'incoming';
    currentLabel: string;
    baseLabel?: string | undefined;
    currentLines: string[];
    baseLines?: string[] | undefined;
    incomingLines: string[];
    contextBefore: string[];
    contextAfter: string[];
  } = null;
  const recentContext: string[] = [];
  let awaitingAfter: ConflictBlock | null = null;

  for (const entry of rawLines) {
    const content = entry.stripped;
    if (!state) {
      if (content.startsWith('<<<<<<<')) {
        awaitingAfter = null;
        const label = content.slice(7).trim() || 'HEAD';
        state = {
          phase: 'current',
          currentLabel: label,
          currentLines: [],
          incomingLines: [],
          contextBefore: recentContext.slice(-2),
          contextAfter: [],
        };
        recentContext.length = 0;
        continue;
      }
      if (awaitingAfter) {
        if (awaitingAfter.contextAfter.length < 2) awaitingAfter.contextAfter.push(content);
        if (awaitingAfter.contextAfter.length >= 2) awaitingAfter = null;
      }
      recentContext.push(content);
      if (recentContext.length > 4) recentContext.shift();
      continue;
    }

    if (content.startsWith('|||||||')) {
      state.phase = 'base';
      state.baseLabel = content.slice(7).trim() || 'base';
      state.baseLines = [];
      continue;
    }
    if (content.startsWith('=======') && /^={7,}\s*$/.test(content)) {
      state.phase = 'incoming';
      continue;
    }
    if (content.startsWith('>>>>>>>')) {
      const incomingLabel = content.slice(7).trim() || 'incoming';
      const block: ConflictBlock = {
        index: blocks.length,
        currentLabel: state.currentLabel,
        incomingLabel,
        ...(state.baseLabel ? { baseLabel: state.baseLabel } : {}),
        currentLines: state.currentLines,
        ...(state.baseLines ? { baseLines: state.baseLines } : {}),
        incomingLines: state.incomingLines,
        contextBefore: state.contextBefore,
        contextAfter: [],
      };
      blocks.push(block);
      awaitingAfter = block;
      state = null;
      continue;
    }
    if (state.phase === 'current') state.currentLines.push(content);
    else if (state.phase === 'base') state.baseLines?.push(content);
    else state.incomingLines.push(content);
  }
  return blocks;
}

export function parsePatch(patch: string): ParsedPatch {
  const preamble: PatchLine[] = [];
  const files: PatchFile[] = [];
  let file: PatchFile | null = null;
  let combinedCols = 0;
  let combinedRawLines: { raw: string; stripped: string }[] = [];
  // Lines a hunk still holds on each side (from its `@@ -a,b +c,d @@`), so a
  // removed `-- x` followed by an added `++ y` stays content, and the hunk ends
  // where its counts do. Null outside a hunk.
  let hunk: { old: number; new: number } | null = null;
  // Whether the open file already had its `---`/`+++` pair: a binary untracked
  // file has no hunk, so the next untracked file's pair must still open a file.
  let headed = false;

  const finalizeFile = () => {
    if (!file) return;
    if (file.combined) {
      file.conflictBlocks = extractConflictBlocks(combinedRawLines);
    } else if (file.lines.some(line => (line.kind === 'add' || line.kind === 'ctx') && line.text.slice(1).startsWith('<<<<<<<'))) {
      // Defensive fallback if a 2-way diff ever contains raw conflict markers.
      const stripped = file.lines
        .filter(line => line.kind === 'add' || line.kind === 'ctx')
        .map(line => ({ raw: line.text, stripped: line.text.slice(1) }));
      const blocks = extractConflictBlocks(stripped);
      if (blocks.length > 0) file.conflictBlocks = blocks;
    }
    combinedCols = 0;
    combinedRawLines = [];
  };

  const lines = patch.split('\n');
  if (lines.at(-1) === '') lines.pop();
  for (let index = 0; index < lines.length; index += 1) {
    const text = lines[index]!;

    // Combined diff header (`diff --cc <path>` or `diff --combined <path>`):
    // always starts a new conflicted file boundary, never swallowed into an earlier hunk.
    if (text.startsWith('diff --cc ') || text.startsWith('diff --combined ')) {
      finalizeFile();
      const target = combinedHeaderPath(text) ?? text.slice(text.indexOf(' ', 5) + 1).trim();
      file = {
        path: target,
        additions: 0,
        deletions: 0,
        binary: false,
        created: false,
        removed: false,
        combined: true,
        conflictBlocks: [],
        lines: [],
      };
      files.push(file);
      hunk = null;
      headed = false;
      continue;
    }

    // Hunk content always starts with a space, `+`, `-` or `\`, so `diff --git ` is always a file header.
    if (text.startsWith('diff --git ')) {
      finalizeFile();
      const names = headerPath(text);
      file = { path: names?.path ?? text.slice(11), oldPath: names?.oldPath, additions: 0, deletions: 0, binary: false, created: false, removed: false, lines: [] };
      files.push(file);
      hunk = null;
      headed = false;
      continue;
    }

    // A file header without `diff --git` (an untracked file's patch, or a plain
    // unified diff) still opens a file: its `---`/`+++` pair names it, and it
    // is never shown as a deleted and an added line.
    const open = !file || (!file.combined && (hunk ? !Number.isFinite(hunk.old) : headed || file.binary));
    if (open && text.startsWith('--- ') && lines[index + 1]?.startsWith('+++ ')) {
      finalizeFile();
      const from = strip(text.slice(4)), to = strip(lines[index + 1]!.slice(4));
      file = { path: to === '/dev/null' ? from : to, oldPath: from === '/dev/null' ? undefined : from, additions: 0, deletions: 0, binary: false, created: from === '/dev/null', removed: to === '/dev/null', lines: [] };
      files.push(file);
      hunk = null;
      headed = true;
      index += 1;
      continue;
    }

    if (!file) {
      preamble.push({ kind: text.startsWith('+') ? 'add' : text.startsWith('-') ? 'del' : text.startsWith('@@') ? 'hunk' : 'ctx', text });
      continue;
    }

    // Combined hunk header (`@@@ -1,4 -1,4 +1,10 @@@` — 3+ `@` chars).
    if (file.combined) {
      const combinedHunkMatch = /^(@{3,})\s+.*\1/.exec(text);
      if (combinedHunkMatch) {
        combinedCols = Math.max(2, combinedHunkMatch[1]!.length - 1);
        hunk = { old: Infinity, new: Infinity };
        file.lines.push({ kind: 'hunk', text });
        continue;
      }
      if (!hunk) {
        if (text.startsWith('+++ ')) { const next = strip(text.slice(4)); if (next !== '/dev/null') file.path = next; headed = true; continue; }
        if (text.startsWith('--- ')) continue;
        if (text.startsWith('index ') || text.startsWith('mode ')) continue;
        if (text.startsWith('Binary files') || text.startsWith('GIT binary patch')) file.binary = true;
        file.lines.push({ kind: META.test(text) ? 'meta' : 'note', text });
        continue;
      }
      if (text.startsWith('\\')) {
        file.lines.push({ kind: 'note', text });
        continue;
      }
      const cols = combinedCols || 2;
      const stripped = text.length >= cols ? text.slice(cols) : text;
      combinedRawLines.push({ raw: text, stripped });
      // Do NOT classify combined `++` conflict lines as green `add` lines.
      file.lines.push({ kind: 'ctx', text });
      continue;
    }

    if (text.startsWith('@@')) {
      const counts = /^@@ -\d+(?:,(\d+))? \+\d+(?:,(\d+))? @@/.exec(text);
      hunk = counts ? { old: Number(counts[1] ?? 1), new: Number(counts[2] ?? 1) } : { old: Infinity, new: Infinity };
      file.lines.push({ kind: 'hunk', text });
      continue;
    }
    if (!hunk) {
      if (text.startsWith('+++ ')) { const next = strip(text.slice(4)); if (next === '/dev/null') file.removed = true; else file.path = next; headed = true; continue; }
      if (text.startsWith('--- ')) { if (strip(text.slice(4)) === '/dev/null') file.created = true; continue; }
      if (text.startsWith('index ')) continue;
      if (text.startsWith('Binary files') || text.startsWith('GIT binary patch')) file.binary = true;
      if (text.startsWith('new file mode')) file.created = true;
      if (text.startsWith('deleted file mode')) file.removed = true;
      file.lines.push({ kind: META.test(text) ? 'meta' : 'note', text });
      continue;
    }
    if (text.startsWith('\\')) { file.lines.push({ kind: 'note', text }); continue; }
    if (text.startsWith('+')) { file.additions += 1; hunk.new -= 1; file.lines.push({ kind: 'add', text }); }
    else if (text.startsWith('-')) { file.deletions += 1; hunk.old -= 1; file.lines.push({ kind: 'del', text }); }
    else { hunk.old -= 1; hunk.new -= 1; file.lines.push({ kind: 'ctx', text }); }
    if (hunk.old <= 0 && hunk.new <= 0) hunk = null;
  }
  finalizeFile();
  for (const entry of files) if (entry.oldPath === entry.path) delete entry.oldPath;
  return { preamble, files };
}

export type FileChange = 'untracked' | 'added' | 'modified' | 'deleted' | 'renamed' | 'copied' | 'conflicted' | 'typeChanged' | 'changed';
/** What one porcelain status column means. */
export function fileChange(code: string, other = ' '): FileChange {
  if (code === 'U' || other === 'U' || (code === 'A' && other === 'A') || (code === 'D' && other === 'D')) return 'conflicted';
  switch (code) {
    case '?': return 'untracked';
    case 'A': return 'added';
    case 'M': return 'modified';
    case 'D': return 'deleted';
    case 'R': return 'renamed';
    case 'C': return 'copied';
    case 'T': return 'typeChanged';
    default: return 'changed';
  }
}

const CONFLICT_MARKER_LINE = /^(<{7}(?:\s|$)|={7}\s*$|>{7}(?:\s|$))/;

/** True when a parsed diff file still contains unresolved Git conflict markers
    (`<<<<<<<`, `=======`, `>>>>>>>`) in the working tree. Deleted marker lines
    (`-` / `--`) are ignored so resolved edits do not trigger false positives. */
export function patchFileHasConflictMarkers(file: PatchFile | null | undefined): boolean {
  if (!file) return false;
  if (file.conflictBlocks && file.conflictBlocks.length > 0) return true;
  for (const line of file.lines) {
    if (line.kind === 'hunk' || line.kind === 'meta' || line.kind === 'note' || line.kind === 'del') continue;
    if (file.combined) {
      if (/^-+/.test(line.text)) continue;
      const stripped = line.text.replace(/^[ +]{1,3}/, '');
      if (CONFLICT_MARKER_LINE.test(stripped)) return true;
    } else if (CONFLICT_MARKER_LINE.test(line.text.slice(1))) {
      return true;
    }
  }
  return false;
}
