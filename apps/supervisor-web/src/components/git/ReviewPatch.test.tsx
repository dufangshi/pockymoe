import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { hunkPatches, ReviewPatch } from './ReviewPatch';
import { parsePatch } from './patch';

const patch = 'diff --git a/a.rs b/a.rs\nindex abc..def 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n@@ -10 +10 @@\n-before\n+after\n';

it('preserves exact headers and isolates each complete hunk for Git apply', () => {
  const hunks = hunkPatches(patch).get('a.rs')!;
  expect(hunks).toHaveLength(2);
  expect(hunks[0]).toContain('index abc..def 100644\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n');
  expect(hunks[0]).not.toContain('before');
  expect(hunks[1]).not.toContain('+new');
});

it('find opens collapsed files, shows match counts, and hunk icon buttons write only that hunk', () => {
  setLocale('en');
  const write = vi.fn().mockResolvedValue({});
  render(<ReviewPatch patch={patch} parsed={parsePatch(patch)} single={false} onSelect={() => {}} split={false} collapsed area="worktree" write={write} busy={false} />);
  expect(screen.queryByText('+after')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Find in diff' }));
  fireEvent.change(screen.getByRole('textbox', { name: 'Find in diff' }), { target: { value: 'after' } });
  expect(screen.getByText('1 / 1')).toBeVisible();
  expect(screen.getByText('+after')).toHaveAttribute('data-match', 'true');
  expect(screen.getByRole('button', { name: 'Collapse file diff: a.rs' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Stage hunk 2 of a.rs' }));
  expect(write).toHaveBeenCalledWith('git/stage', { patch: hunkPatches(patch).get('a.rs')![1] });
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

it('keeps selected lines when pointer events bubble from the comment dialog', () => {
  setLocale('en');
  const insert = vi.fn().mockReturnValue(true);
  render(<ReviewPatch patch={patch} parsed={parsePatch(patch)} single={false} onSelect={() => {}} split={false} collapsed={false} area="turn" write={undefined} busy={false} onReviewQuote={insert} />);
  const line = screen.getByText('+new');
  const selection = window.getSelection()!;
  const range = document.createRange();
  range.selectNodeContents(line);
  selection.removeAllRanges();
  selection.addRange(range);
  fireEvent.mouseUp(line);
  fireEvent.click(screen.getByRole('button', { name: 'Comment' }));
  selection.removeAllRanges();
  const comment = screen.getByRole('textbox', { name: 'Comment' });
  fireEvent.mouseUp(comment);
  fireEvent.change(comment, { target: { value: 'Handle malformed input.' } });
  const add = screen.getByRole('button', { name: 'Add comment' });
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
