import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { formatLineRange, hunkPatches, ReviewPatch } from './ReviewPatch';
import { parsePatch } from './patch';

const patch = 'diff --git a/a.rs b/a.rs\nindex abc..def 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n@@ -10 +10 @@\n-before\n+after\n';

it('preserves exact headers and isolates each complete hunk for Git apply', () => {
  const hunks = hunkPatches(patch).get('a.rs')!;
  expect(hunks).toHaveLength(2);
  expect(hunks[0]).toContain('index abc..def 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n');
  expect(hunks[0]).not.toContain('before');
  expect(hunks[1]).not.toContain('+new');
});

it('formats single lines as file:N and multi-line ranges as file:N–M', () => {
  expect(formatLineRange('src/auth.ts', 1, 1)).toBe('src/auth.ts:1');
  expect(formatLineRange('src/auth.ts', 4, 9)).toBe('src/auth.ts:4–9');
  expect(formatLineRange('src/auth.ts', 12)).toBe('src/auth.ts:12');
});

it('find opens collapsed files, shows match counts, and hunk icon buttons write only that hunk', () => {
  setLocale('en');
  const write = vi.fn().mockResolvedValue({});
  const { container } = render(
    <ReviewPatch patch={patch} parsed={parsePatch(patch)} single={false} onSelect={() => {}} split={false} collapsed area="worktree" write={write} busy={false} />,
  );
  expect(container.querySelector('[data-text="after"]')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Find in diff' }));
  fireEvent.change(screen.getByRole('textbox', { name: 'Find in diff' }), { target: { value: 'after' } });
  expect(screen.getByText('1 / 1')).toBeVisible();
  expect(container.querySelector('[data-text="after"]')).toHaveAttribute('data-match', 'true');
  expect(screen.getByRole('button', { name: 'Collapse file diff: a.rs' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Stage hunk 2 of a.rs' }));
  expect(write).toHaveBeenCalledWith('git/stage', { patch: hunkPatches(patch).get('a.rs')![1] });
});

it('renders dual line numbers in unified and split views and separates sign from code', () => {
  setLocale('en');
  const mixedPatch = [
    'diff --git a/src/demo.ts b/src/demo.ts',
    '--- a/src/demo.ts',
    '+++ b/src/demo.ts',
    '@@ -4,3 +4,3 @@',
    ' const keep = true;',
    '-const oldVal = 1;',
    '+const newVal = 2;',
    ' export { keep };',
    '',
  ].join('\n');

  const unified = render(
    <ReviewPatch patch={mixedPatch} parsed={parsePatch(mixedPatch)} single={false} onSelect={() => {}} split={false} collapsed={false} area="worktree" write={undefined} busy={false} />,
  );
  const rows = Array.from(unified.container.querySelectorAll('.thread-git-row'));
  expect(rows).toHaveLength(4);
  // Context line 4 shows old=4, new=4
  expect(Array.from(rows[0]!.querySelectorAll('.thread-git-line-num')).map(n => n.textContent)).toEqual(['4', '4']);
  // Deleted line 5 shows old=5, new=''
  expect(Array.from(rows[1]!.querySelectorAll('.thread-git-line-num')).map(n => n.textContent)).toEqual(['5', '']);
  // Added line 5 shows old='', new=5
  expect(Array.from(rows[2]!.querySelectorAll('.thread-git-line-num')).map(n => n.textContent)).toEqual(['', '5']);
  // Sign and code live in separate spans for spacing (G1-26)
  expect(rows[2]!.querySelector('.thread-git-line-sign')?.textContent).toBe('+');
  expect(rows[2]!.querySelector('.thread-git-line-code')?.textContent).toBe('const newVal = 2;');
  unified.unmount();

  // Split mode shows old line number on deleted lines and new line number on added lines
  const splitView = render(
    <ReviewPatch patch={mixedPatch} parsed={parsePatch(mixedPatch)} single={false} onSelect={() => {}} split collapsed={false} area="worktree" write={undefined} busy={false} />,
  );
  const delRow = splitView.container.querySelector('.thread-git-row[data-row-kind="del"]')!;
  const addRow = splitView.container.querySelector('.thread-git-row[data-row-kind="add"]')!;
  expect(Array.from(delRow.querySelectorAll('.thread-git-line-num')).map(n => [n.getAttribute('data-col'), n.textContent])).toEqual([['old', '5']]);
  expect(Array.from(addRow.querySelectorAll('.thread-git-line-num')).map(n => [n.getAttribute('data-col'), n.textContent])).toEqual([['new', '5']]);
  splitView.unmount();

  // Brand-new file drops the empty old-number column in unified mode
  const newFilePatch = 'diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+first\n+second\n';
  const created = render(
    <ReviewPatch patch={newFilePatch} parsed={parsePatch(newFilePatch)} single={false} onSelect={() => {}} split={false} collapsed={false} area="worktree" write={undefined} busy={false} />,
  );
  expect(created.container.querySelectorAll('.thread-git-line-num[data-col="old"]')).toHaveLength(0);
  expect(Array.from(created.container.querySelectorAll('.thread-git-line-num[data-col="new"]')).map(n => n.textContent)).toEqual(['1', '2']);
});

it('renders Unstage hunk icon button for index diffs and applies data-wrap', () => {
  setLocale('en');
  const write = vi.fn().mockResolvedValue({});
  const { container } = render(
    <ReviewPatch patch={patch} parsed={parsePatch(patch)} single={false} onSelect={() => {}} split={false} collapsed={false} wrap area="index" write={write} busy={false} />,
  );
  expect(container.querySelector('.thread-git-review')).toHaveAttribute('data-wrap', 'true');
  fireEvent.click(screen.getByRole('button', { name: 'Unstage hunk 1 of a.rs' }));
  expect(write).toHaveBeenCalledWith('git/unstage', { patch: hunkPatches(patch).get('a.rs')![0] });
});

it('explains why hunk buttons are unavailable when whitespace is ignored and offers a quick turn-off button', () => {
  setLocale('en');
  const onDisable = vi.fn();
  render(
    <ReviewPatch
      patch={patch}
      parsed={parsePatch(patch)}
      single={false}
      onSelect={() => {}}
      split={false}
      collapsed={false}
      area="worktree"
      write={undefined}
      hunkActionsDisabledReason="whitespace"
      onDisableIgnoreWhitespace={onDisable}
      busy={false}
    />,
  );
  expect(screen.getByTestId('git-hunk-disabled-notice')).toHaveTextContent('Ignore whitespace is on — per-hunk stage and discard are unavailable.');
  expect(screen.getAllByText('Whitespace ignored')).toHaveLength(2);
  fireEvent.click(screen.getByRole('button', { name: 'Turn off ignore whitespace' }));
  expect(onDisable).toHaveBeenCalledTimes(1);
});

it('shows old -> new rename banner in single-file diffs even when patch omits rename headers', () => {
  setLocale('en');
  const singlePatch = 'diff --git a/src/router.ts b/src/router.ts\n--- a/src/router.ts\n+++ b/src/router.ts\n@@ -1 +1 @@\n-old\n+new\n';
  render(
    <ReviewPatch
      patch={singlePatch}
      parsed={parsePatch(singlePatch)}
      single
      renamedFrom="src/old_router.ts"
      onSelect={() => {}}
      split={false}
      collapsed={false}
      area="index"
      write={undefined}
      busy={false}
    />,
  );
  const banner = screen.getByTestId('git-rename-banner');
  expect(banner).toHaveTextContent('Renamed from src/old_router.ts');
  expect(banner).toHaveTextContent('src/router.ts');
});

it('captures Ctrl+F inside the diff without propagating and restores focus on Escape', async () => {
  setLocale('en');
  const parentKeyDown = vi.fn();
  const { container } = render(
    <div onKeyDown={parentKeyDown}>
      <ReviewPatch patch={patch} parsed={parsePatch(patch)} single={false} onSelect={() => {}} split={false} collapsed={false} area="worktree" write={undefined} busy={false} />
    </div>,
  );
  const diffRoot = container.querySelector<HTMLElement>('.thread-git-patch')!;
  expect(diffRoot).toHaveAttribute('data-native-find', 'true');

  // Focus a control inside the diff, press Ctrl+F -> diff Find opens, parent handler never fires.
  const collapseBtn = screen.getByRole('button', { name: 'Collapse file diff: a.rs' });
  collapseBtn.focus();
  expect(document.activeElement).toBe(collapseBtn);
  fireEvent.keyDown(collapseBtn, { key: 'f', ctrlKey: true });
  const findInput = await screen.findByRole('textbox', { name: 'Find in diff' });
  await waitFor(() => expect(document.activeElement).toBe(findInput));
  expect(parentKeyDown).not.toHaveBeenCalled();

  // Press Escape in Find -> closes Find without propagating Escape and returns focus to collapseBtn.
  fireEvent.keyDown(findInput, { key: 'Escape' });
  expect(screen.queryByRole('textbox', { name: 'Find in diff' })).toBeNull();
  expect(parentKeyDown).not.toHaveBeenCalled();
  await waitFor(() => expect(document.activeElement).toBe(collapseBtn));
});

it('addresses Git-quoted UTF-8 paths without changing patch bytes', () => {
  const quoted = 'diff --git "a/\\303\\251.rs" "b/\\303\\251.rs"\n--- "a/\\303\\251.rs"\n+++ "b/\\303\\251.rs"\n@@ -1 +1 @@\n-a\n+b\n';
  expect(hunkPatches(quoted).get('é.rs')).toEqual([quoted]);
});

it('quotes a line via the gutter + button, formats single line cleanly, labels destination "Add to message", and confirms arrival', () => {
  setLocale('en');
  const insert = vi.fn().mockReturnValue(true);
  const onViewThread = vi.fn();
  render(
    <ReviewPatch
      patch={patch}
      parsed={parsePatch(patch)}
      single={false}
      onSelect={() => {}}
      split={false}
      collapsed={false}
      area="turn"
      write={undefined}
      busy={false}
      onReviewQuote={insert}
      onViewThread={onViewThread}
    />,
  );

  // Gutter + affordance opens the Quote in thread dialog for a single line
  const addLineBtn = screen.getAllByRole('button', { name: 'Quote line 1 of a.rs in thread' })[1]!;
  fireEvent.click(addLineBtn);
  const dialog = screen.getByRole('dialog', { name: 'Quote in thread' });
  expect(dialog).toBeVisible();
  expect(dialog).toHaveTextContent('a.rs:1');
  expect(dialog).not.toHaveTextContent('a.rs:1–1');
  expect(dialog).toHaveTextContent('Adds this code snippet and note to the thread message composer.');

  const textarea = screen.getByPlaceholderText('Write what you want the agent to inspect or change…');
  expect(textarea).toHaveClass('thread-git-comment-input');
  fireEvent.change(textarea, { target: { value: 'Handle malformed input.' } });
  fireEvent.click(screen.getByRole('button', { name: 'Add to message' }));

  expect(insert).toHaveBeenCalledWith(expect.objectContaining({ path: 'a.rs', startLine: 1, endLine: 1, text: 'new', comment: 'Handle malformed input.' }));
  const notice = screen.getByTestId('git-quote-notice');
  expect(notice).toHaveTextContent('Added to message (a.rs:1)');
  fireEvent.click(screen.getByRole('button', { name: 'View message' }));
  expect(onViewThread).toHaveBeenCalledTimes(1);
});

it('supports gutter drag multi-line range selection and touch long-press on phones', () => {
  vi.useFakeTimers();
  try {
    setLocale('en');
    const multiPatch = 'diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n+line one\n+line two\n+line three\n';
    const insert = vi.fn().mockReturnValue(true);
    const { container } = render(
      <ReviewPatch
        patch={multiPatch}
        parsed={parsePatch(multiPatch)}
        single={false}
        onSelect={() => {}}
        split={false}
        collapsed={false}
        area="worktree"
        write={undefined}
        busy={false}
        onReviewQuote={insert}
      />,
    );

    // Mouse drag from line 1 to line 3 across gutter + button
    const rows = Array.from(container.querySelectorAll('.thread-git-row'));
    const add1 = screen.getByRole('button', { name: 'Quote line 1 of a.rs in thread' });
    fireEvent.pointerDown(add1, { button: 0, pointerType: 'mouse' });
    fireEvent.pointerEnter(rows[2]!);
    fireEvent.pointerUp(window);
    const dialog = screen.getByRole('dialog', { name: 'Quote in thread' });
    expect(dialog).toHaveTextContent('a.rs:1–3');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));

    // Touch long-press on row 2 opens quote dialog after 450ms
    fireEvent.touchStart(rows[1]!, { touches: [{ clientX: 20, clientY: 20 }] });
    act(() => { vi.advanceTimersByTime(500); });
    const phoneDialog = screen.getByRole('dialog', { name: 'Quote in thread' });
    expect(phoneDialog).toHaveTextContent('a.rs:2');
  } finally {
    vi.useRealTimers();
  }
});

it('keeps selected lines when pointer events bubble from the comment dialog', () => {
  setLocale('en');
  const insert = vi.fn().mockReturnValue(true);
  const { container } = render(
    <ReviewPatch patch={patch} parsed={parsePatch(patch)} single={false} onSelect={() => {}} split={false} collapsed={false} area="turn" write={undefined} busy={false} onReviewQuote={insert} />,
  );
  const line = container.querySelector('[data-kind="add"][data-text="new"]')!;
  const selection = window.getSelection()!;
  const range = document.createRange();
  range.selectNodeContents(line);
  selection.removeAllRanges();
  selection.addRange(range);
  fireEvent.mouseUp(line);
  fireEvent.click(screen.getByRole('button', { name: 'Quote in thread' }));
  selection.removeAllRanges();
  const comment = screen.getByRole('textbox', { name: 'Comment' });
  fireEvent.mouseUp(comment);
  fireEvent.change(comment, { target: { value: 'Handle malformed input.' } });
  const add = screen.getByRole('button', { name: 'Add to message' });
  fireEvent.mouseUp(add);
  fireEvent.click(add);
  expect(insert).toHaveBeenCalledWith(expect.objectContaining({ path: 'a.rs', startLine: 1, endLine: 1, text: 'new', comment: 'Handle malformed input.' }));
});

it('highlights visible code files with syntax tokens and skips oversized diffs with a note', async () => {
  setLocale('en');
  const rsPatch = 'diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n-pub fn old_value() -> u32 { 1 }\n+pub fn new_value() -> u32 { 2 }\n';
  const { container } = render(
    <ReviewPatch patch={rsPatch} parsed={parsePatch(rsPatch)} single={false} onSelect={() => {}} split={false} collapsed={false} area="worktree" write={undefined} busy={false} />,
  );
  await waitFor(() => expect(container.querySelector('pre[data-highlighted="true"]')).toBeTruthy());
  const tokens = container.querySelectorAll('.thread-git-tok');
  expect(tokens.length).toBeGreaterThan(2);
  expect(Array.from(tokens).some(el => Boolean((el as HTMLElement).style.color))).toBe(true);

  const bigPatch = `diff --git a/src/big.ts b/src/big.ts\n--- /dev/null\n+++ b/src/big.ts\n@@ -0,0 +1,5 @@\n${Array.from({ length: 5 }, (_, i) => `+export const n${i} = ${i};`).join('\n')}\n`;
  const big = render(
    <ReviewPatch
      patch={bigPatch}
      parsed={parsePatch(bigPatch)}
      single={false}
      onSelect={() => {}}
      split={false}
      collapsed={false}
      area="worktree"
      write={undefined}
      busy={false}
      highlightLimits={{ maxLines: 2, maxChars: 1000, maxLineLength: 200 }}
    />,
  );
  expect(big.getByText('Syntax highlighting skipped for this large diff.')).toBeVisible();
  expect(big.container.querySelector('pre[data-highlighted="true"]')).toBeNull();
});

it('sizes line-number columns to the largest line number in each file across 4, 5, and 6 digits (G2-06)', () => {
  setLocale('en');
  const multiScalePatch = [
    'diff --git a/small.ts b/small.ts',
    '--- a/small.ts',
    '+++ b/small.ts',
    '@@ -10,2 +10,2 @@',
    '-const a = 1;',
    '+const a = 2;',
    'diff --git a/mid.ts b/mid.ts',
    '--- a/mid.ts',
    '+++ b/mid.ts',
    '@@ -4990,2 +4990,2 @@',
    '-const mid = 1;',
    '+const mid = 2;',
    'diff --git a/big.ts b/big.ts',
    '--- a/big.ts',
    '+++ b/big.ts',
    '@@ -12000,2 +12000,2 @@',
    '-const big = 1;',
    '+const big = 2;',
    'diff --git a/huge.ts b/huge.ts',
    '--- a/huge.ts',
    '+++ b/huge.ts',
    '@@ -120000,2 +120000,2 @@',
    '-const huge = 1;',
    '+const huge = 2;',
    '',
  ].join('\n');

  for (const split of [false, true]) {
    const view = render(
      <ReviewPatch
        patch={multiScalePatch}
        parsed={parsePatch(multiScalePatch)}
        single={false}
        onSelect={() => {}}
        split={split}
        collapsed={false}
        area="worktree"
        write={undefined}
        busy={false}
      />,
    );
    const digitsByFile = Object.fromEntries(
      Array.from(view.container.querySelectorAll<HTMLElement>('section[data-patch-file]')).map(sec => {
        const pre = sec.querySelector<HTMLElement>('pre')!;
        return [sec.dataset.patchFile!, [pre.dataset.lineDigits, pre.style.getPropertyValue('--git-line-num-digits')]];
      }),
    );
    expect(digitsByFile).toEqual({
      'small.ts': ['3', '3'],
      'mid.ts': ['4', '4'],
      'big.ts': ['5', '5'],
      'huge.ts': ['6', '6'],
    });
    view.unmount();
  }
});

it('deepens only the changed words of paired lines, in unified and split views', () => {
  setLocale('en');
  const words = [
    'diff --git a/src/pay.ts b/src/pay.ts', '--- a/src/pay.ts', '+++ b/src/pay.ts', '@@ -1,3 +1,3 @@',
    '-const total = price * 0.8;', '+const total = price * 0.9;', '-first', '+completely different', ' keep', '',
  ].join('\n');
  for (const split of [false, true]) {
    const { container, unmount } = render(
      <ReviewPatch patch={words} parsed={parsePatch(words)} single={false} onSelect={() => {}} split={split} collapsed={false} area="worktree" write={undefined} busy={false} />,
    );
    const marks = Array.from(container.querySelectorAll('.diff-word')).map(node => [node.getAttribute('data-side'), node.textContent]);
    expect(marks).toEqual([['remove', '8'], ['add', '9']]);
    unmount();
  }
});
