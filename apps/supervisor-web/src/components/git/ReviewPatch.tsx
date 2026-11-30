import { Fragment, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode, type RefObject } from 'react';
import { ChevronDown, ChevronRight, ChevronUp, ExternalLink, Minus, Plus, Search, Undo2, X } from 'lucide-react';
import { CopyButton, MiddleName, PathChip, type PromptQuote, matchesModKey, useAppShellNav, useThemeFeature } from '@pockymoe/thread-ui';
import { formatNumber, translate } from '@pockymoe/thread-ui/i18n';
import { FormDialog } from '../FormDialog';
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
import { CHANGE_LETTER } from './GitFileList';
import { parsePatch, type FileChange, type ParsedPatch, type PatchFile, type PatchLine } from './patch';
import type { Write } from './GitActions';

const EAGER_HIGHLIGHT_FILES = 4;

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

function renderTokenSpan(token: DiffTokenSpan, key: number) {
  const style: CSSProperties = {};
  if (token.color) style.color = token.color;
  if (token.fontStyle) {
    if (token.fontStyle & 1) style.fontStyle = 'italic';
    if (token.fontStyle & 2) style.fontWeight = 600;
    if (token.fontStyle & 4) style.textDecoration = 'underline';
  }
  return <span key={key} className="thread-git-tok" style={style}>{token.content}</span>;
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
    const match = /^@@ -(\d+)(?:,\d+)? \+(\d+)/.exec(line.text);
    if (match) { old = Number(match[1]); next = Number(match[2]); }
    const change = line.kind === 'del' || line.kind === 'add';
    if (!change) { row += Math.max(deleted, added); deleted = 0; added = 0; }
    const gridRow = change ? row + (line.kind === 'del' ? deleted++ : added++) : row++;
    const number = line.kind === 'del' ? old : next;
    if (line.kind === 'del' || line.kind === 'ctx') old++;
    if (line.kind === 'add' || line.kind === 'ctx') next++;
    return { ...line, number, gridRow };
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

export interface ReviewPatchExtras {
  /** Takes the comment instead of `onReviewQuote` (PR review drafts need the side). */
  onLineComment?: ((comment: LineComment) => boolean) | undefined;
  /** A second action in the comment window, e.g. ask an agent about the lines. */
  secondaryComment?: { label: string; run(comment: LineComment): void } | undefined;
  commentLabel?: string | undefined;
  /** Shown under a line in the unified view (review threads and drafts). */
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
  onReviewQuote?: ((quote: PromptQuote) => boolean) | undefined;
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
  const canComment = !!(onReviewQuote || onLineComment);
  const [commenting, setCommenting] = useState(false);
  const [comment, setComment] = useState('');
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

  const capture = () => {
    // Dialog pointer events bubble through React portals. Keep the selected
    // lines while editing/submitting the comment, even after DOM selection clears.
    if (!canComment || commenting) return;
    const selected = window.getSelection();
    if (!selected || selected.isCollapsed || !root.current?.contains(selected.anchorNode) || !root.current.contains(selected.focusNode)) { setSelection(null); return; }
    const parent = (node: Node | null) => (node instanceof Element ? node : node?.parentElement)?.closest<HTMLElement>('[data-line]');
    const a = parent(selected.anchorNode), b = parent(selected.focusNode);
    if (!a || !b || a.dataset.file !== b.dataset.file || a.dataset.side !== b.dataset.side) return;
    const start = Math.min(Number(a.dataset.line), Number(b.dataset.line)), end = Math.max(Number(a.dataset.line), Number(b.dataset.line));
    const text = Array.from(root.current.querySelectorAll<HTMLElement>('[data-line]')).filter(node => node.dataset.file === a.dataset.file && node.dataset.side === a.dataset.side && Number(node.dataset.line) >= start && Number(node.dataset.line) <= end).map(node => node.dataset.text).join('\n');
    setSelectedSide(a.dataset.side === 'old' ? 'old' : 'new');
    setSelection({ path: a.dataset.file!, startLine: start, endLine: end, text, from: 'user', turn: null, turnId: null, itemId: null });
  };

  const showStandaloneFindButton = !hideFind && findOpen === undefined;
  const activeMatchIndex = totalMatches > 0 ? Math.min(match, totalMatches - 1) : 0;

  return (
    <div
      ref={root}
      className="thread-git-review thread-git-patch"
      data-native-find="true"
      data-split={split || undefined}
      data-wrap={wrap || undefined}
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
      {(showStandaloneFindButton || selection) ? (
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
          {selection ? (
            <button
              type="button"
              className="thread-git-button thread-git-comment-selection"
              onClick={() => setCommenting(true)}
            >
              {commentLabel ?? gt('comment')}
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
        const hasMatch = !!needle && file.lines.some(line => line.kind !== 'meta' && line.kind !== 'hunk' && line.text.toLocaleLowerCase().includes(needle));
        const showFileHeader = !single || Boolean(fileHeader);
        const open = !showFileHeader
          ? true
          : (hasMatch || (overrides[file.path] ?? (defaultClosed ? !defaultClosed(file.path) : !collapsed)));
        const change = patchFileChange(file);
        const eligibility = eligibilityByPath.get(file.path);
        const fileTokens = tokensByKey[`${tokenKeyPrefix}${file.path}`];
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
                <span className="thread-git-letter" data-change={change} aria-hidden="true">{CHANGE_LETTER[change]}</span>
                {!single ? (
                  <button
                    type="button"
                    className="thread-git-patch-file-path"
                    aria-label={translate('workbench.gitViewFile', { path: file.path })}
                    title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}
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
            {file.oldPath && <p className="thread-git-file-note">{gt(file.lines.some(line => line.kind === 'hunk') ? 'renamedFrom' : 'renamedOnly', { path: file.oldPath })}</p>}
            {!file.binary && file.created && !file.lines.some(line => line.kind === 'hunk') && <p className="thread-git-file-note">{gt('emptyFile')}</p>}

            {open && eligibility && !eligibility.eligible && eligibility.reason === 'tooLarge' ? (
              <p className="thread-git-file-note" data-highlight-skipped="tooLarge">{gt('highlightSkippedLarge')}</p>
            ) : null}

            {open && file.lines.some(line => line.kind !== 'meta') ? (
              <pre data-highlighted={Boolean(fileTokens) || undefined} data-lang={eligibility?.eligible ? eligibility.lang : undefined}>
                {numbered(file.lines).map((line, index) => {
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
                        ) : null}
                        {'\n'}
                      </span>
                    );
                  }
                  const hit = !!needle && line.text.toLocaleLowerCase().includes(needle);
                  const side = line.kind === 'del' ? 'old' : 'new';
                  const spans = (line.kind === 'ctx' || line.kind === 'add' || line.kind === 'del') ? fileTokens?.get(index) : undefined;
                  const sign = line.text.slice(0, 1);
                  const row = (
                    <span
                      key={index}
                      className="thread-git-line"
                      style={{ gridRow: split ? line.gridRow : undefined }}
                      data-kind={line.kind}
                      data-match={hit || undefined}
                      data-file={file.path}
                      data-line={['ctx', 'add', 'del'].includes(line.kind) ? line.number : undefined}
                      data-side={side}
                      data-text={line.text.slice(1)}
                    >
                      {spans ? (
                        <>
                          <span className="thread-git-line-sign">{sign}</span>
                          {spans.map(renderTokenSpan)}
                        </>
                      ) : (line.text || ' ')}{'\n'}
                    </span>
                  );
                  const note = !split && annotation && ['ctx', 'add', 'del'].includes(line.kind) ? annotation(file.path, side, line.number) : null;
                  return note ? <Fragment key={index}>{row}<span className="thread-git-annotation">{note}</span></Fragment> : row;
                })}
              </pre>
            ) : null}
          </section>
        );
      })}

      {commenting && selection && (
        <FormDialog secondary title={commentLabel ?? gt('addComment')} onClose={() => setCommenting(false)}>
          <PathChip path={`${selection.path}:${selection.startLine}–${selection.endLine}`} />
          <blockquote className="thread-git-comment-quote">{selection.text}</blockquote>
          <textarea aria-label={gt('comment')} value={comment} onChange={event => setComment(event.target.value)} />
          <div className="form-dialog-actions">
            <button type="button" className="relay-button-secondary min-h-10 px-4 text-sm" onClick={() => setCommenting(false)}>{gt('cancel')}</button>
            {secondaryComment && (
              <button
                type="button"
                className="relay-button-secondary min-h-10 px-4 text-sm"
                disabled={!comment.trim()}
                onClick={() => {
                  secondaryComment.run({ path: selection.path ?? '', side: selectedSide, startLine: selection.startLine ?? 0, endLine: selection.endLine ?? 0, text: selection.text, comment: comment.trim() });
                  setComment(''); setSelection(null); setCommenting(false);
                }}
              >
                {secondaryComment.label}
              </button>
            )}
            <button
              type="button"
              className="relay-button-primary min-h-10 px-4 text-sm"
              disabled={!comment.trim()}
              onClick={() => {
                const done = onLineComment
                  ? onLineComment({ path: selection.path ?? '', side: selectedSide, startLine: selection.startLine ?? 0, endLine: selection.endLine ?? 0, text: selection.text, comment: comment.trim() })
                  : onReviewQuote?.({ ...selection, comment: comment.trim() });
                if (done) { setComment(''); setSelection(null); setCommenting(false); }
              }}
            >
              {commentLabel ?? gt('addComment')}
            </button>
          </div>
        </FormDialog>
      )}
    </div>
  );
}
