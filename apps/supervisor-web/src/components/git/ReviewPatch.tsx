import { Fragment, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode, type RefObject } from 'react';
import { ChevronDown, ChevronRight, ChevronUp, ExternalLink, Minus, Plus, Search, Undo2, X } from 'lucide-react';
import { ChangeLetter, CopyButton, flashPlace, LineNote, LineNoteEditor, notesAtLine, useQuoteNotes, useQuoteScope, diffTokenColor, diffWordMarks, markTokens, MiddleName, PathChip, type InsertQuoteOptions, type PromptQuote, type WordRange, matchesModKey, useAppShellNav, useThemeFeature } from '@pockymoe/thread-ui';
import { formatNumber, translate } from '@pockymoe/thread-ui/i18n';
import { gitText as gt } from '../../lib/gitI18n';
import {
  checkDiffHighlightEligibility,
  DEFAULT_DIFF_HIGHLIGHT_LIMITS,
  getGraphChatHighlighter,
  highlightPatchFile,
  syntaxThemeFor,
  type DiffHighlightLimits,
  type DiffLineTokens,
  type DiffTokenSpan,
} from './diffHighlight';
import { parsePatch, type FileChange, type ParsedPatch, type PatchFile, type PatchLine } from './patch';
import type { Write } from './GitActions';
import './git-diff.css';

const EAGER_HIGHLIGHT_FILES = 4;
const LONG_PRESS_MS = 450;
const LONG_PRESS_MOVE_PX = 10;

function subscribeEffectiveTheme(onChange: () => void) {
  if (typeof MutationObserver === 'undefined' || typeof document === 'undefined') return () => {};
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme-effective'] });
  return () => observer.disconnect();
}

function readDocumentEffectiveTheme(): 'light' | 'dark' {
  if (typeof document === 'undefined') return 'dark';
  return document.documentElement.dataset.themeEffective === 'light' ? 'light' : 'dark';
}

function useDiffSyntaxTheme(): string {
  const navTheme = useAppShellNav()?.effectiveTheme;
  const docTheme = useSyncExternalStore(subscribeEffectiveTheme, readDocumentEffectiveTheme, () => 'dark');
  const cssPalette = useThemeFeature('code.cssSyntaxPalette');
  const effective = navTheme ?? docTheme;
  return syntaxThemeFor(effective === 'dark', cssPalette);
}

const NO_MARKS: Map<number, WordRange[]> = new Map();
const marksByFile = new WeakMap<PatchFile, Map<number, WordRange[]>>();
/** Changed words of a file's paired lines, compared once per parsed file. */
function wordMarksOf(file: PatchFile) {
  if (file.combined) return NO_MARKS;
  let marks = marksByFile.get(file);
  if (!marks) {
    marks = diffWordMarks(file.lines, line => line.kind === 'del' ? 'remove' : line.kind === 'add' || line.kind === 'note' ? line.kind : null, line => line.text.slice(1));
    marksByFile.set(file, marks);
  }
  return marks;
}

function renderTokenSpan(content: string, token: DiffTokenSpan, key: number, marked: boolean, kind: PatchLine['kind']) {
  const style: CSSProperties = {};
  if (token.color) style.color = kind === 'ctx' ? token.color : diffTokenColor(token.color, marked);
  if (token.fontStyle) {
    if (token.fontStyle & 1) style.fontStyle = 'italic';
    if (token.fontStyle & 2) style.fontWeight = 600;
    if (token.fontStyle & 4) style.textDecoration = 'underline';
  }
  return <span key={key} className={marked ? 'thread-git-tok diff-word' : 'thread-git-tok'} data-side={marked ? kind === 'del' ? 'remove' : 'add' : undefined} style={style}>{content}</span>;
}

/** Format a file + line range concisely: `file:N` for one line, `file:N–M` for a range. */
export function formatLineRange(path: string, startLine?: number, endLine?: number): string {
  if (startLine != null && endLine != null && endLine !== startLine) {
    return `${path}:${startLine}–${endLine}`;
  }
  if (startLine != null) {
    return `${path}:${startLine}`;
  }
  return path;
}

/** Keep Git's exact file header and one complete hunk, including newline markers. */
export function hunkPatches(patch: string): Map<string, string[]> {
  const result = new Map<string, string[]>();
  for (const file of patch.split(/(?=^diff --git )/m)) {
    const chunks = file.split(/(?=^@@ )/m);
    const header = chunks.shift() ?? '';
    const path = parsePatch(file).files[0]?.path;
    if (path && !header.includes('rename from')) result.set(path, chunks.filter(hunk => hunk.startsWith('@@ ')).map(hunk => header + hunk));
  }
  return result;
}

function numbered(lines: PatchLine[]) {
  let old = 0, next = 0, row = 1, deleted = 0, added = 0;
  return lines.map(line => {
    // Every other grid row is left for what is written under a line.
    const match = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line.text);
    if (match) { old = Number(match[1]); next = Number(match[2]); }
    const change = line.kind === 'del' || line.kind === 'add';
    if (!change) { row += Math.max(deleted, added); deleted = 0; added = 0; }
    const gridRow = change ? row + (line.kind === 'del' ? deleted++ : added++) : row++;
    const oldNumber = (line.kind === 'del' || line.kind === 'ctx') ? old : null;
    const newNumber = (line.kind === 'add' || line.kind === 'ctx') ? next : null;
    const number = line.kind === 'del' ? old : next;
    if (line.kind === 'del' || line.kind === 'ctx') old++;
    if (line.kind === 'add' || line.kind === 'ctx') next++;
    return { ...line, oldNumber, newNumber, number, gridRow: gridRow * 2 };
  });
}

function patchFileChange(file: PatchFile): FileChange {
  if (file.created) return 'added';
  if (file.removed) return 'deleted';
  if (file.oldPath) return 'renamed';
  return 'modified';
}

/** A comment on selected diff lines, with the side they are on. */
export interface LineComment { path: string; side: 'old' | 'new'; startLine: number; endLine: number; text: string; comment: string }

interface GutterDragState {
  file: string;
  side: 'old' | 'new';
  startLine: number;
  endLine: number;
}

export interface ReviewPatchExtras {
  /** Takes the comment instead of `onReviewQuote` (PR review drafts need the side). */
  onLineComment?: ((comment: LineComment) => boolean) | undefined;
  /** A second action beside a comment being written, e.g. ask an agent about the lines. */
  secondaryComment?: { label: string; run(comment: LineComment): void } | undefined;
  commentLabel?: string | undefined;
  /** Shown under a line (review threads and drafts). */
  annotation?: ((path: string, side: 'old' | 'new', line: number) => ReactNode) | undefined;
  /** Extra controls in a file's heading row (e.g. Viewed). */
  fileHeader?: ((file: PatchFile) => ReactNode) | undefined;
  /** A file's closed state before the reader opens or closes it. */
  defaultClosed?: ((path: string) => boolean) | undefined;
  /** Hide the internal Find trigger button (the host toolbar has its own). */
  hideFind?: boolean | undefined;
  /** Soft-wrap long diff lines instead of scrolling horizontally. */
  wrap?: boolean | undefined;
  /** Controlled inline find bar visibility (used by the Git panel's diff toolbar). */
  findOpen?: boolean | undefined;
  onFindOpenChange?: ((open: boolean) => void) | undefined;
  /** Optional external Find trigger ref used as focus fallback when Find closes. */
  findTriggerRef?: RefObject<HTMLButtonElement | null> | undefined;
  /** Open the file in the workspace editor / file viewer from a multi-file diff header. */
  onOpenFile?: ((path: string) => void) | undefined;
  /** Optional size limits for syntax highlighting (primarily for tests). */
  highlightLimits?: DiffHighlightLimits | undefined;
  /** Reason per-hunk stage/discard buttons are disabled on a writable uncommitted diff. */
  hunkActionsDisabledReason?: 'whitespace' | 'truncated' | undefined;
  /** Quick recovery button when `hunkActionsDisabledReason === 'whitespace'`. */
  onDisableIgnoreWhitespace?: (() => void) | undefined;
  /** Fallback previous path for single-file renamed diffs when git diff omits rename headers. */
  renamedFrom?: string | undefined;
  /** Subtle stale/loading cue while keeping previous diff visible across file/whitespace switches. */
  refreshing?: boolean | undefined;
  /** The way back to the conversation, offered under a comment where this covers it (a phone). */
  onViewThread?: (() => void) | undefined;
  /** Brings a line of a file into view, once per `key`. */
  reveal?: { path: string; line: number; side: 'old' | 'new'; key: number } | undefined;
}

export function ReviewPatch({
  patch,
  parsed,
  split,
  collapsed,
  area,
  write,
  busy,
  onReviewQuote,
  single,
  onSelect,
  onLineComment,
  secondaryComment,
  commentLabel,
  annotation,
  fileHeader,
  defaultClosed,
  hideFind,
  wrap = false,
  findOpen,
  onFindOpenChange,
  findTriggerRef,
  onOpenFile,
  highlightLimits = DEFAULT_DIFF_HIGHLIGHT_LIMITS,
  hunkActionsDisabledReason,
  onDisableIgnoreWhitespace,
  renamedFrom,
  refreshing = false,
  onViewThread,
  reveal,
}: {
  single: boolean;
  onSelect(path: string): void;
  patch: string;
  parsed: ParsedPatch;
  split: boolean;
  collapsed: boolean;
  area: string;
  write: Write | undefined;
  busy: boolean;
  onReviewQuote?: ((quote: PromptQuote, options?: InsertQuoteOptions) => boolean) | undefined;
} & ReviewPatchExtras) {
  const root = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const standaloneFindRef = useRef<HTMLButtonElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const [internalFinding, setInternalFinding] = useState(false);
  const finding = findOpen ?? internalFinding;
  const setFinding = (next: boolean | ((value: boolean) => boolean)) => {
    const resolved = typeof next === 'function' ? next(finding) : next;
    if (onFindOpenChange) onFindOpenChange(resolved);
    else setInternalFinding(resolved);
  };
  const captureReturnFocus = () => {
    const active = document.activeElement;
    if (active instanceof HTMLElement && active !== document.body && !active.closest('.thread-git-find-bar')) {
      previousFocusRef.current = active;
    }
  };
  const closeFind = () => {
    const prev = previousFocusRef.current;
    const target = (prev && prev.isConnected && !prev.closest('.thread-git-find-bar'))
      ? prev
      : findTriggerRef?.current ?? standaloneFindRef.current ?? root.current;
    previousFocusRef.current = null;
    setFinding(false);
    setQuery('');
    queueMicrotask(() => { target?.focus(); });
  };

  const [query, setQuery] = useState('');
  const [match, setMatch] = useState(0);
  const [selection, setSelection] = useState<PromptQuote | null>(null);
  const [selectedSide, setSelectedSide] = useState<'old' | 'new'>('new');
  const isQuoteMode = !onLineComment && !commentLabel;
  const scope = useQuoteScope();
  // Comments for the thread wait in its composer; without one there is nowhere to add them.
  const { connected, notes } = useQuoteNotes(isQuoteMode ? scope?.notes : null);
  const canComment = !!(onLineComment || (onReviewQuote && (connected || !scope)));
  const [commenting, setCommenting] = useState(false);
  // What is typed outlives a refresh of the diff and a change of line.
  const draftRef = useRef('');
  const [gutterDrag, setGutterDrag] = useState<GutterDragState | null>(null);
  const gutterDragRef = useRef<GutterDragState | null>(null);
  const suppressNextAddClickRef = useRef(false);
  const lastClickedLineRef = useRef<{ file: string; side: 'old' | 'new'; line: number } | null>(null);
  const longPressTimerRef = useRef<number | null>(null);
  const longPressOriginRef = useRef<{ x: number; y: number } | null>(null);
  const syncingScrollRef = useRef(false);

  const hunks = useMemo(() => hunkPatches(patch), [patch]);
  const [overrides, setOverrides] = useState<Record<string, boolean>>({});
  const shikiTheme = useDiffSyntaxTheme();
  const [visiblePaths, setVisiblePaths] = useState<Set<string>>(() => new Set());
  const [tokensByKey, setTokensByKey] = useState<Record<string, DiffLineTokens>>({});
  const sectionNodes = useRef(new Map<string, HTMLElement>());
  const observerRef = useRef<IntersectionObserver | null>(null);

  const eligibilityByPath = useMemo(() => {
    const map = new Map<string, ReturnType<typeof checkDiffHighlightEligibility>>();
    for (const file of parsed.files) {
      map.set(file.path, checkDiffHighlightEligibility(file, highlightLimits));
    }
    return map;
  }, [parsed.files, highlightLimits]);

  useEffect(() => { setOverrides({}); }, [collapsed, patch]);

  useEffect(() => () => {
    if (longPressTimerRef.current !== null) {
      window.clearTimeout(longPressTimerRef.current);
      longPressTimerRef.current = null;
    }
  }, []);

  // Eagerly seed the first visible open files so initial paint highlights right away
  // even when IntersectionObserver has not fired yet (or in test environments).
  useEffect(() => {
    const initial = new Set<string>();
    for (const file of parsed.files) {
      if (initial.size >= EAGER_HIGHLIGHT_FILES && !single) break;
      const showFileHeader = !single || Boolean(fileHeader);
      const isOpen = !showFileHeader
        ? true
        : (defaultClosed ? !defaultClosed(file.path) : !collapsed);
      if (isOpen && eligibilityByPath.get(file.path)?.eligible) {
        initial.add(file.path);
      }
    }
    setVisiblePaths(initial);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [patch, parsed.files, single, collapsed]);

  useEffect(() => {
    if (typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver(
      entries => {
        const revealed: string[] = [];
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const filePath = (entry.target as HTMLElement).dataset.patchFile;
          if (filePath) revealed.push(filePath);
        }
        if (revealed.length > 0) {
          setVisiblePaths(current => {
            let changed = false;
            for (const item of revealed) {
              if (!current.has(item)) { changed = true; break; }
            }
            if (!changed) return current;
            const next = new Set(current);
            for (const item of revealed) next.add(item);
            return next;
          });
        }
      },
      { rootMargin: '360px 0px', threshold: 0 },
    );
    observerRef.current = observer;
    for (const node of sectionNodes.current.values()) {
      observer.observe(node);
    }
    return () => {
      observer.disconnect();
      observerRef.current = null;
    };
  }, [patch]);

  const registerSection = useCallback((filePath: string) => (node: HTMLElement | null) => {
    const previous = sectionNodes.current.get(filePath);
    if (previous && observerRef.current) observerRef.current.unobserve(previous);
    if (node) {
      sectionNodes.current.set(filePath, node);
      if (observerRef.current) observerRef.current.observe(node);
    } else {
      sectionNodes.current.delete(filePath);
    }
  }, []);

  const tokenKeyPrefix = `${shikiTheme}\0`;
  const pendingFiles = useMemo(() => {
    const list: { file: PatchFile; lang: string; key: string }[] = [];
    for (const file of parsed.files) {
      const eligibility = eligibilityByPath.get(file.path);
      if (!eligibility?.eligible) continue;
      const hasMatch = Boolean(query) && file.lines.some(line => line.kind !== 'meta' && line.kind !== 'hunk' && line.text.toLocaleLowerCase().includes(query.toLocaleLowerCase()));
      const showFileHeader = !single || Boolean(fileHeader);
      const isOpen = !showFileHeader
        ? true
        : (hasMatch || (overrides[file.path] ?? (defaultClosed ? !defaultClosed(file.path) : !collapsed)));
      if (!isOpen) continue;
      if (!single && !visiblePaths.has(file.path)) continue;
      const key = `${tokenKeyPrefix}${file.path}`;
      if (tokensByKey[key]) continue;
      list.push({ file, lang: eligibility.lang, key });
    }
    return list;
  }, [parsed.files, eligibilityByPath, query, single, fileHeader, overrides, defaultClosed, collapsed, visiblePaths, tokenKeyPrefix, tokensByKey]);

  useEffect(() => {
    setTokensByKey({});
  }, [patch]);

  useEffect(() => {
    if (pendingFiles.length === 0) return;
    let active = true;
    const langs = [...new Set(pendingFiles.map(item => item.lang))];
    void getGraphChatHighlighter(langs).then(highlighter => {
      if (!active) return;
      const queue = [...pendingFiles];
      const processChunk = () => {
        if (!active || queue.length === 0) return;
        const batch = queue.splice(0, 3);
        const computed: Record<string, DiffLineTokens> = {};
        for (const item of batch) {
          computed[item.key] = highlightPatchFile(highlighter, item.file, item.lang, shikiTheme, highlightLimits);
        }
        setTokensByKey(current => ({ ...current, ...computed }));
        if (queue.length > 0 && active) {
          window.setTimeout(processChunk, 0);
        }
      };
      processChunk();
    }).catch(() => {});
    return () => { active = false; };
  }, [pendingFiles, shikiTheme, highlightLimits]);

  useEffect(() => {
    if (finding) {
      if (!previousFocusRef.current) captureReturnFocus();
      queueMicrotask(() => { search.current?.focus(); search.current?.select(); });
    } else {
      setQuery('');
    }
  }, [finding]);

  const needle = query.toLocaleLowerCase();
  const totalMatches = useMemo(() => {
    if (!needle) return 0;
    let count = 0;
    for (const file of parsed.files) {
      for (const line of file.lines) {
        if (line.kind !== 'meta' && line.kind !== 'hunk' && line.text.toLocaleLowerCase().includes(needle)) count++;
      }
    }
    return count;
  }, [parsed.files, needle]);

  const move = (delta: number) => {
    const matches = root.current?.querySelectorAll<HTMLElement>('[data-match="true"]');
    if (!matches?.length) return;
    const index = (match + delta + matches.length) % matches.length;
    setMatch(index);
    matches[index]?.scrollIntoView?.({ block: 'center' });
  };

  const openCommentForRange = useCallback((filePath: string, side: 'old' | 'new', rawStart: number, rawEnd: number) => {
    if (!canComment) return;
    const start = Math.min(rawStart, rawEnd);
    const end = Math.max(rawStart, rawEnd);
    const nodes = Array.from(root.current?.querySelectorAll<HTMLElement>('[data-line]') ?? []).filter(
      node => node.dataset.file === filePath && node.dataset.side === side && Number(node.dataset.line) >= start && Number(node.dataset.line) <= end,
    );
    const text = nodes.map(node => node.dataset.text ?? '').join('\n');
    setSelectedSide(side);
    setSelection({ path: filePath, startLine: start, endLine: end, text, from: 'user', turn: null, turnId: null, itemId: null });
    setCommenting(true);
    window.getSelection()?.removeAllRanges();
  }, [canComment]);

  const openLine = (path: string, side: 'old' | 'new', line: number, extend: boolean) => {
    const last = lastClickedLineRef.current;
    if (extend && last?.file === path && last.side === side) { openCommentForRange(path, side, last.line, line); return; }
    lastClickedLineRef.current = { file: path, side, line };
    openCommentForRange(path, side, line, line);
  };

  // Finalize gutter pointer drag selection on mouseup anywhere in the window.
  useEffect(() => {
    if (!gutterDrag) return;
    const onPointerUp = () => {
      const current = gutterDragRef.current;
      gutterDragRef.current = null;
      setGutterDrag(null);
      if (current) {
        suppressNextAddClickRef.current = true;
        window.setTimeout(() => { suppressNextAddClickRef.current = false; }, 0);
        lastClickedLineRef.current = { file: current.file, side: current.side, line: current.endLine };
        openCommentForRange(current.file, current.side, current.startLine, current.endLine);
      }
    };
    window.addEventListener('pointerup', onPointerUp, { once: true });
    window.addEventListener('pointercancel', onPointerUp, { once: true });
    return () => {
      window.removeEventListener('pointerup', onPointerUp);
      window.removeEventListener('pointercancel', onPointerUp);
    };
  }, [gutterDrag, openCommentForRange]);

  const handleSplitCodeScroll = useCallback((event: React.UIEvent<HTMLSpanElement>) => {
    if (!split || wrap || syncingScrollRef.current) return;
    const target = event.currentTarget;
    const side = target.closest<HTMLElement>('[data-side]')?.dataset.side;
    const pre = target.closest('pre');
    if (!side || !pre) return;
    const left = target.scrollLeft;
    syncingScrollRef.current = true;
    for (const peer of Array.from(pre.querySelectorAll<HTMLElement>(`[data-side="${side}"] .thread-git-line-code`))) {
      if (peer !== target && peer.scrollLeft !== left) {
        peer.scrollLeft = left;
      }
    }
    syncingScrollRef.current = false;
  }, [split, wrap]);

  const capture = () => {
    // Dialog pointer events bubble through React portals. Keep the selected
    // lines while editing/submitting the comment, even after DOM selection clears.
    if (!canComment || commenting) return;
    const selected = window.getSelection();
    if (!selected || selected.isCollapsed || !root.current?.contains(selected.anchorNode) || !root.current.contains(selected.focusNode)) { setSelection(null); return; }
    const parent = (node: Node | null) => (node instanceof Element ? node : node?.parentElement)?.closest<HTMLElement>('[data-line]');
    const a = parent(selected.anchorNode), b = parent(selected.focusNode);
    if (!a || !b || a.dataset.file !== b.dataset.file) return;
    // PR line reviews require a single diff side; thread quotes allow spanning del+add lines gracefully.
    if (onLineComment && a.dataset.side !== b.dataset.side) return;
    const allFileLines = Array.from(root.current.querySelectorAll<HTMLElement>('[data-line]')).filter(
      node => node.dataset.file === a.dataset.file,
    );
    if (a.dataset.side === b.dataset.side) {
      const start = Math.min(Number(a.dataset.line), Number(b.dataset.line));
      const end = Math.max(Number(a.dataset.line), Number(b.dataset.line));
      const text = allFileLines
        .filter(node => node.dataset.side === a.dataset.side && Number(node.dataset.line) >= start && Number(node.dataset.line) <= end)
        .map(node => node.dataset.text ?? '')
        .join('\n');
      setSelectedSide(a.dataset.side === 'old' ? 'old' : 'new');
      setSelection({ path: a.dataset.file!, startLine: start, endLine: end, text, from: 'user', turn: null, turnId: null, itemId: null });
      return;
    }
    const idxA = allFileLines.indexOf(a);
    const idxB = allFileLines.indexOf(b);
    if (idxA < 0 || idxB < 0) return;
    const rangeNodes = allFileLines.slice(Math.min(idxA, idxB), Math.max(idxA, idxB) + 1);
    const newSideNodes = rangeNodes.filter(node => node.dataset.side === 'new');
    const lineBasis = newSideNodes.length > 0 ? newSideNodes : rangeNodes;
    const nums = lineBasis.map(node => Number(node.dataset.line)).filter(Number.isFinite);
    const start = nums.length ? Math.min(...nums) : Number(a.dataset.line);
    const end = nums.length ? Math.max(...nums) : Number(b.dataset.line);
    const text = rangeNodes.map(node => node.dataset.text ?? '').join('\n');
    setSelectedSide('new');
    setSelection({ path: a.dataset.file!, startLine: start, endLine: end, text, from: 'user', turn: null, turnId: null, itemId: null });
  };

  const triggerLabel = commentLabel ?? (isQuoteMode ? gt('quoteInThread') : gt('comment'));
  const submitLabel = commentLabel ?? (isQuoteMode ? translate('chat.lineNoteSave') : gt('addComment'));
  const isFileOpen = (file: PatchFile) => {
    if (single && !fileHeader) return true;
    const hasMatch = !!needle && file.lines.some(line => line.kind !== 'meta' && line.kind !== 'hunk' && line.text.toLocaleLowerCase().includes(needle));
    return hasMatch || (overrides[file.path] ?? (defaultClosed ? !defaultClosed(file.path) : !collapsed));
  };
  const finishComment = () => {
    const { path, endLine } = selection ?? {};
    draftRef.current = '';
    setSelection(null);
    setCommenting(false);
    const line = Array.from(root.current?.querySelectorAll<HTMLElement>('[data-line]') ?? []).find(node =>
      node.dataset.file === path && node.dataset.side === selectedSide && Number(node.dataset.line) === endLine);
    line?.closest('.thread-git-row')?.querySelector<HTMLElement>('.thread-git-line-add')?.focus({ preventScroll: true });
  };
  const lineComment = (comment: string): LineComment => ({ path: selection?.path ?? '', side: selectedSide, startLine: selection?.startLine ?? 0, endLine: selection?.endLine ?? 0, text: selection?.text ?? '', comment: comment.trim() });
  const saveComment = (value: string) => {
    if (!selection) return;
    const comment = value.trim();
    const done = onLineComment
      ? onLineComment(lineComment(comment))
      : onReviewQuote?.({ ...selection, ...(selectedSide === 'old' ? { side: 'old' as const } : {}), ...(comment ? { comment } : {}) }, { keepFocus: true });
    if (done) finishComment();
  };
  const editor = commenting && selection ? (
    <LineNoteEditor key="editor" comment={draftRef.current} prose={!isQuoteMode} saveLabel={submitLabel}
      label={`${triggerLabel} ${formatLineRange(selection.path ?? '', selection.startLine, selection.endLine)}`}
      placeholder={isQuoteMode ? undefined : gt('reviewCommentPlaceholder')}
      secondary={secondaryComment ? { label: secondaryComment.label, run: value => { secondaryComment.run(lineComment(value)); finishComment(); } } : undefined}
      onDraft={value => { draftRef.current = value; }} onSave={saveComment} onCancel={finishComment} />
  ) : null;
  const commentedRow = (path: string, side: 'old' | 'new', line: number) => Boolean(editor) && selection?.path === path && selectedSide === side && line === selection.endLine;
  // The commented line can go while the comment is being written: it stays, above the diff.
  const editorPlaced = Boolean(editor) && parsed.files.some(file => file.path === selection?.path && isFileOpen(file)
    && numbered(file.lines).some(line => (line.kind === 'del') === (selectedSide === 'old') && line.number === selection.endLine && (line.kind === 'ctx' || line.kind === 'add' || line.kind === 'del')));
  useEffect(() => { if (commenting && !editorPlaced && !draftRef.current.trim()) { setCommenting(false); setSelection(null); } }, [commenting, editorPlaced]);

  const revealed = useRef(0);
  useEffect(() => {
    if (!reveal || revealed.current === reveal.key || refreshing) return;
    const row = Array.from(root.current?.querySelectorAll<HTMLElement>('[data-line]') ?? []).find(node =>
      node.dataset.file === reveal.path && node.dataset.side === reveal.side && Number(node.dataset.line) === reveal.line)?.closest<HTMLElement>('.thread-git-row');
    if (!row) return;
    revealed.current = reveal.key;
    flashPlace(row);
    row.querySelector<HTMLElement>('.thread-git-line-add')?.focus({ preventScroll: true });
  }, [reveal, parsed, refreshing]);

  const showStandaloneFindButton = !hideFind && findOpen === undefined;
  const activeMatchIndex = totalMatches > 0 ? Math.min(match, totalMatches - 1) : 0;
  const hasAnyHunks = useMemo(
    () => parsed.files.some(file => file.lines.some(line => line.kind === 'hunk')),
    [parsed.files],
  );
  const showHunkDisabledReason = Boolean(
    hunkActionsDisabledReason && !write && (area === 'worktree' || area === 'index') && hasAnyHunks,
  );
  return (
    <div
      ref={root}
      className="thread-git-review thread-git-patch"
      data-native-find="true"
      data-split={split || undefined}
      data-wrap={wrap || undefined}
      data-refreshing={refreshing || undefined}
      aria-busy={refreshing || undefined}
      onMouseUp={capture}
      onTouchEnd={capture}
      onKeyDown={event => {
        if (matchesModKey(event) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'f') {
          event.preventDefault();
          event.stopPropagation();
          if (!finding) captureReturnFocus();
          setFinding(true);
          queueMicrotask(() => { search.current?.focus(); search.current?.select(); });
        }
      }}
      tabIndex={0}
    >
      {(showStandaloneFindButton || (selection && !commenting)) ? (
        <div className="thread-git-review-bar">
          {showStandaloneFindButton ? (
            <button
              ref={standaloneFindRef}
              type="button"
              className="thread-git-button"
              onClick={() => {
                if (finding) closeFind();
                else { captureReturnFocus(); setFinding(true); queueMicrotask(() => search.current?.focus()); }
              }}
            >
              <Search size={13} aria-hidden="true" />
              <span>{gt('find')}</span>
            </button>
          ) : null}
          {selection && !commenting ? (
            <button
              type="button"
              className="thread-git-button thread-git-comment-selection"
              onClick={() => setCommenting(true)}
            >
              {triggerLabel}
            </button>
          ) : null}
        </div>
      ) : null}

      {editor && !editorPlaced ? <div className="thread-git-note-adrift"><PathChip path={formatLineRange(selection?.path ?? '', selection?.startLine, selection?.endLine)} />{editor}</div> : null}

      {showHunkDisabledReason && hunkActionsDisabledReason ? (
        <div className="thread-git-diff-notice" role="status" data-testid="git-hunk-disabled-notice">
          <span className="thread-git-diff-notice-text">
            {gt(hunkActionsDisabledReason === 'whitespace' ? 'whitespaceHunkNotice' : 'truncatedHunkNotice')}
          </span>
          {hunkActionsDisabledReason === 'whitespace' && onDisableIgnoreWhitespace ? (
            <button
              type="button"
              className="thread-git-diff-notice-action"
              onClick={onDisableIgnoreWhitespace}
            >
              {gt('turnOffWhitespace')}
            </button>
          ) : null}
        </div>
      ) : null}

      {finding ? (
        <div className="thread-git-find-bar">
          <Search size={13} aria-hidden="true" className="thread-git-find-icon" />
          <input
            ref={search}
            type="text"
            aria-label={gt('find')}
            placeholder={gt('findPlaceholder')}
            value={query}
            onChange={event => { setQuery(event.target.value); setMatch(0); }}
            onKeyDown={event => {
              if (event.key === 'Enter') { event.preventDefault(); move(event.shiftKey ? -1 : 1); }
              if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); closeFind(); }
            }}
          />
          {query ? (
            <span className="thread-git-find-count" aria-live="polite">
              {gt('findCount', { current: formatNumber(totalMatches > 0 ? activeMatchIndex + 1 : 0), total: formatNumber(totalMatches) })}
            </span>
          ) : null}
          <button type="button" className="thread-git-icon" disabled={totalMatches === 0} onClick={() => move(-1)} aria-label={gt('previousMatch')} title={gt('previousMatch')}>
            <ChevronUp size={14} aria-hidden="true" />
          </button>
          <button type="button" className="thread-git-icon" disabled={totalMatches === 0} onClick={() => move(1)} aria-label={gt('nextMatch')} title={gt('nextMatch')}>
            <ChevronDown size={14} aria-hidden="true" />
          </button>
          <button type="button" className="thread-git-icon" onClick={closeFind} aria-label={gt('closeFind')} title={gt('closeFind')}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {parsed.preamble.length > 0 && <pre>{parsed.preamble.map(line => line.text).join('\n')}</pre>}

      {parsed.files.map(file => {
        const showFileHeader = !single || Boolean(fileHeader);
        const open = isFileOpen(file);
        const effectiveOldPath = file.oldPath ?? (single && !refreshing && parsed.files.length === 1 && renamedFrom && renamedFrom !== file.path ? renamedFrom : undefined);
        const change = effectiveOldPath ? 'renamed' : patchFileChange(file);
        const eligibility = eligibilityByPath.get(file.path);
        const fileTokens = tokensByKey[`${tokenKeyPrefix}${file.path}`];
        const wordMarks = open && (single || visiblePaths.has(file.path)) ? wordMarksOf(file) : NO_MARKS;
        const numberedLines = numbered(file.lines);
        const hasOldLines = numberedLines.some(item => item.oldNumber !== null);
        const maxLineNumber = numberedLines.reduce(
          (max, item) => Math.max(max, item.oldNumber ?? 0, item.newNumber ?? 0),
          0,
        );
        const lineNumDigits = Math.max(3, String(maxLineNumber).length);
        let hunk = -1;

        return (
          <section key={file.path} ref={registerSection(file.path)} data-patch-file={file.path} className="thread-git-patch-file">
            {showFileHeader ? (
              <div className="thread-git-patch-file-head">
                <button
                  type="button"
                  className="thread-git-patch-collapse"
                  aria-expanded={open}
                  aria-label={`${open ? gt('collapseFileDiff') : gt('expandFileDiff')}: ${file.path}`}
                  onClick={() => {
                    const nextOpen = !open;
                    setOverrides(value => ({ ...value, [file.path]: nextOpen }));
                    if (nextOpen) {
                      setVisiblePaths(current => {
                        if (current.has(file.path)) return current;
                        const next = new Set(current);
                        next.add(file.path);
                        return next;
                      });
                    }
                  }}
                >
                  {open ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
                </button>
                <ChangeLetter change={change} />
                {!single ? (
                  <button
                    type="button"
                    className="thread-git-patch-file-path"
                    aria-label={translate('workbench.gitViewFile', { path: file.path })}
                    title={effectiveOldPath ? `${effectiveOldPath} → ${file.path}` : file.path}
                    onClick={() => onSelect(file.path)}
                  >
                    <MiddleName name={file.path} />
                  </button>
                ) : (
                  <span className="thread-git-patch-file-chip">
                    <PathChip path={file.path} />
                  </span>
                )}
                {file.binary ? (
                  <span className="thread-git-dim thread-git-file-kind">{gt('binary')}</span>
                ) : (file.additions > 0 || file.deletions > 0) ? (
                  <span className="thread-git-stat" title={gt('statTitle', { added: formatNumber(file.additions), removed: formatNumber(file.deletions) })}>
                    {file.additions > 0 ? <ins>+{formatNumber(file.additions)}</ins> : null}
                    {file.deletions > 0 ? <del>−{formatNumber(file.deletions)}</del> : null}
                  </span>
                ) : null}
                <span className="thread-git-patch-file-tools">
                  {!single ? <CopyButton value={file.path} label={gt('copyPath')} /> : null}
                  {onOpenFile && !file.removed ? (
                    <button
                      type="button"
                      className="thread-git-icon"
                      aria-label={`${gt('openFile')}: ${file.path}`}
                      title={gt('openFile')}
                      onClick={() => onOpenFile(file.path)}
                    >
                      <ExternalLink size={13} aria-hidden="true" />
                    </button>
                  ) : null}
                  {fileHeader?.(file)}
                </span>
              </div>
            ) : null}

            {file.binary && <p className="thread-git-file-note">{gt(file.created ? 'binaryNew' : file.removed ? 'binaryDeleted' : 'binaryChanged')}</p>}
            {effectiveOldPath ? (
              <div className="thread-git-rename-banner" data-testid="git-rename-banner">
                <span className="thread-git-rename-banner-label">
                  <span>{gt(file.lines.some(line => line.kind === 'hunk') ? 'renamedFrom' : 'renamedOnly', { path: effectiveOldPath })}</span>
                  <span className="thread-git-rename-banner-arrow" aria-hidden="true">→</span>
                  <MiddleName name={file.path} className="thread-git-rename-banner-path" />
                </span>
              </div>
            ) : null}
            {!file.binary && file.created && !file.lines.some(line => line.kind === 'hunk') && <p className="thread-git-file-note">{gt('emptyFile')}</p>}

            {open && eligibility && !eligibility.eligible && eligibility.reason === 'tooLarge' ? (
              <p className="thread-git-file-note" data-highlight-skipped="tooLarge">{gt('highlightSkippedLarge')}</p>
            ) : null}

            {open && file.lines.some(line => line.kind !== 'meta') ? (
              <pre
                data-highlighted={Boolean(fileTokens) || undefined}
                data-lang={eligibility?.eligible ? eligibility.lang : undefined}
                data-line-digits={lineNumDigits}
                style={{ '--git-line-num-digits': lineNumDigits } as CSSProperties}
              >
                {numberedLines.map((line, index) => {
                  if (line.kind === 'meta') return null;
                  if (line.kind === 'hunk') {
                    hunk++;
                    const hunkPatch = hunks.get(file.path)?.[hunk];
                    const hunkVars = { path: file.path, n: formatNumber(hunk + 1) };
                    return (
                      <span key={index} className="thread-git-line thread-git-hunk-line" style={{ gridRow: split ? line.gridRow : undefined }} data-kind="hunk">
                        <span className="thread-git-hunk-text">{line.text}</span>
                        {write && hunkPatch && (area === 'worktree' || area === 'index') ? (
                          <span className="thread-git-hunk-actions">
                            {area === 'index' ? (
                              <button
                                type="button"
                                className="thread-git-hunk-btn"
                                disabled={busy}
                                aria-label={gt('unstageHunkNamed', hunkVars)}
                                title={gt('unstageHunkNamed', hunkVars)}
                                onClick={() => { void write('git/unstage', { patch: hunkPatch }).catch(() => {}); }}
                              >
                                <Minus size={13} aria-hidden="true" />
                              </button>
                            ) : (
                              <>
                                <button
                                  type="button"
                                  className="thread-git-hunk-btn"
                                  disabled={busy}
                                  aria-label={gt('stageHunkNamed', hunkVars)}
                                  title={gt('stageHunkNamed', hunkVars)}
                                  onClick={() => { void write('git/stage', { patch: hunkPatch }).catch(() => {}); }}
                                >
                                  <Plus size={13} aria-hidden="true" />
                                </button>
                                <button
                                  type="button"
                                  className="thread-git-hunk-btn is-danger"
                                  disabled={busy}
                                  aria-label={gt('discardHunkNamed', hunkVars)}
                                  title={gt('discardHunkNamed', hunkVars)}
                                  onClick={() => { void write('git/discard', { patch: hunkPatch }).catch(() => {}); }}
                                >
                                  <Undo2 size={13} aria-hidden="true" />
                                </button>
                              </>
                            )}
                          </span>
                        ) : showHunkDisabledReason && hunkActionsDisabledReason ? (
                          <span className="thread-git-hunk-reason">
                            {gt(hunkActionsDisabledReason === 'whitespace' ? 'hunkDisabledWhitespace' : 'hunkDisabledTruncated')}
                          </span>
                        ) : null}
                        {'\n'}
                      </span>
                    );
                  }
                  if (line.kind === 'note') {
                    return (
                      <span key={index} className="thread-git-row" style={{ gridRow: split ? line.gridRow : undefined }} data-row-kind="note">
                        <span className="thread-git-gutter" aria-hidden="true" />
                        <span className="thread-git-line" data-kind="note">{line.text}</span>
                        {'\n'}
                      </span>
                    );
                  }
                  const hit = !!needle && line.text.toLocaleLowerCase().includes(needle);
                  const side: 'old' | 'new' = line.kind === 'del' ? 'old' : 'new';
                  const spans = (line.kind === 'ctx' || line.kind === 'add' || line.kind === 'del') ? fileTokens?.get(index) : undefined;
                  const sign = line.text.slice(0, 1);
                  const code = line.text.slice(1);
                  const inDragRange = (commenting && selection?.path === file.path && selectedSide === side && line.number >= (selection.startLine ?? 0) && line.number <= (selection.endLine ?? 0)) || Boolean(
                    gutterDrag
                    && gutterDrag.file === file.path
                    && gutterDrag.side === side
                    && line.number >= Math.min(gutterDrag.startLine, gutterDrag.endLine)
                    && line.number <= Math.max(gutterDrag.startLine, gutterDrag.endLine),
                  );
                  const showOldCol = split ? line.kind !== 'add' && (line.kind === 'del' || hasOldLines) : hasOldLines;
                  const showNewCol = split ? line.kind !== 'del' : true;
                  const lineAddLabel = onLineComment
                    ? gt('commentLineLabel', { path: file.path, line: line.number })
                    : gt('quoteLineLabel', { path: file.path, line: line.number });

                  const row = (
                    <span
                      key={index}
                      className="thread-git-row"
                      style={{ gridRow: split ? line.gridRow : undefined }}
                      data-row-kind={line.kind}
                      data-comment-range={inDragRange || undefined}
                      onPointerEnter={() => {
                        const drag = gutterDragRef.current;
                        if (!drag || drag.file !== file.path || drag.side !== side) return;
                        if (drag.endLine !== line.number) {
                          const next = { ...drag, endLine: line.number };
                          gutterDragRef.current = next;
                          setGutterDrag(next);
                        }
                      }}
                      onTouchStart={event => {
                        if (!canComment || event.touches.length !== 1) return;
                        const touch = event.touches[0]!;
                        longPressOriginRef.current = { x: touch.clientX, y: touch.clientY };
                        if (longPressTimerRef.current !== null) window.clearTimeout(longPressTimerRef.current);
                        longPressTimerRef.current = window.setTimeout(() => {
                          longPressTimerRef.current = null;
                          openCommentForRange(file.path, side, line.number, line.number);
                        }, LONG_PRESS_MS);
                      }}
                      onTouchMove={event => {
                        if (longPressTimerRef.current === null || !longPressOriginRef.current || event.touches.length !== 1) return;
                        const touch = event.touches[0]!;
                        const dx = touch.clientX - longPressOriginRef.current.x;
                        const dy = touch.clientY - longPressOriginRef.current.y;
                        if (Math.hypot(dx, dy) > LONG_PRESS_MOVE_PX) {
                          window.clearTimeout(longPressTimerRef.current);
                          longPressTimerRef.current = null;
                        }
                      }}
                      onTouchEnd={() => {
                        if (longPressTimerRef.current !== null) {
                          window.clearTimeout(longPressTimerRef.current);
                          longPressTimerRef.current = null;
                        }
                      }}
                      onTouchCancel={() => {
                        if (longPressTimerRef.current !== null) {
                          window.clearTimeout(longPressTimerRef.current);
                          longPressTimerRef.current = null;
                        }
                      }}
                    >
                      <span className="thread-git-gutter" data-quoting={canComment || undefined} onClick={canComment ? () => openLine(file.path, side, line.number, false) : undefined}>
                        {canComment ? (
                          <button
                            type="button"
                            className="thread-git-line-add"
                            aria-label={lineAddLabel}
                            title={triggerLabel}
                            onPointerDown={event => {
                              if ((event.button !== undefined && event.button !== 0) || event.pointerType === 'touch') return;
                              event.preventDefault();
                              if (event.shiftKey && lastClickedLineRef.current?.file === file.path && lastClickedLineRef.current.side === side) {
                                const start = lastClickedLineRef.current.line;
                                suppressNextAddClickRef.current = true;
                                window.setTimeout(() => { suppressNextAddClickRef.current = false; }, 0);
                                openCommentForRange(file.path, side, start, line.number);
                                return;
                              }
                              const drag: GutterDragState = { file: file.path, side, startLine: line.number, endLine: line.number };
                              gutterDragRef.current = drag;
                              setGutterDrag(drag);
                            }}
                            onClick={event => {
                              event.stopPropagation();
                              if (!suppressNextAddClickRef.current) openLine(file.path, side, line.number, event.shiftKey);
                            }}
                          >
                            <Plus aria-hidden="true" />
                          </button>
                        ) : null}
                        {showOldCol ? (
                          <span className="thread-git-line-num" data-col="old" aria-hidden="true">
                            {line.oldNumber ?? ''}
                          </span>
                        ) : null}
                        {showNewCol ? (
                          <span className="thread-git-line-num" data-col="new" aria-hidden="true">
                            {line.newNumber ?? ''}
                          </span>
                        ) : null}
                      </span>
                      <span
                        className="thread-git-line"
                        data-kind={line.kind}
                        data-match={hit || undefined}
                        data-file={file.path}
                        data-line={line.number}
                        data-side={side}
                        data-text={code}
                      >
                        <span className="thread-git-line-sign">{sign}</span>
                        <span
                          className="thread-git-line-code"
                          onScroll={split && !wrap ? handleSplitCodeScroll : undefined}
                        >
                          {spans || wordMarks.has(index)
                            ? markTokens<DiffTokenSpan>(spans ?? [{ content: code }], wordMarks.get(index)).map((piece, at) => renderTokenSpan(piece.content, piece.token, at, piece.marked, line.kind))
                            : code}
                        </span>
                      </span>
                      {'\n'}
                    </span>
                  );
                  const under = annotation?.(file.path, side, line.number);
                  const own = notes.length ? notesAtLine(notes, file.path, side, line.number, code) : [];
                  const writing = commentedRow(file.path, side, line.number);
                  return <Fragment key={index}>
                    {row}
                    {under || own.length || writing ? (
                      <div className="thread-git-under" data-side={line.kind === 'ctx' ? undefined : side} style={{ gridRow: split ? line.gridRow + 1 : undefined }}>
                        {under ? <div className="thread-git-annotation">{under}</div> : null}
                        {own.length || writing ? <div className="line-notes">
                          {own.map(note => <LineNote key={note.id} note={note} />)}
                          {writing ? editor : null}
                          {onViewThread && own.length && !writing ? <button type="button" className="quote-text-button thread-git-view-message" onClick={onViewThread}>{gt('viewMessage')}</button> : null}
                        </div> : null}
                      </div>
                    ) : null}
                  </Fragment>;
                })}
              </pre>
            ) : null}
          </section>
        );
      })}

    </div>
  );
}
