import { act, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { QuoteNotes, type PromptQuote, type QuoteNote, type QuoteScope } from '@pockymoe/thread-ui';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { SplitThreadSelection } from '../components/WorkbenchThreadPicker';
import { useSendQuotes } from './useSendQuotes';

afterEach(() => vi.useRealTimers());

const quote = (extra: Partial<PromptQuote> = {}): PromptQuote => ({ text: 'x', from: 'user', turn: 3, turnId: 't3', itemId: 'm1', path: 'src/a.ts', startLine: 2, endLine: 2, comment: 'why?', ...extra });
const note = (n: string, value = quote()): QuoteNote & { remove: ReturnType<typeof vi.fn> } => ({ id: `q${n}`, n, quote: value, save: vi.fn(), remove: vi.fn() });
const target = () => {
  const notes = new QuoteNotes();
  const insert = vi.fn(() => true);
  return { scope: { connect: () => () => {}, insert, reveal: vi.fn(), notes } satisfies QuoteScope, insert };
};
const here: SplitThreadSelection = { deviceId: 'device', workspaceId: 'shop', threadId: 'other', title: 'Other' };

function setup() {
  setLocale('en', false);
  let send!: ReturnType<typeof useSendQuotes>;
  const open = vi.fn();
  const notes = [note('1'), note('2', { text: 'an answer', from: 'assistant', turn: 3, turnId: 't3', itemId: 'm1' })];
  const onAct = vi.fn();
  function Page() {
    send = useSendQuotes({ deviceId: 'device', workspace: { id: 'shop', absPath: '/code/shop/' }, open });
    return <div data-testid="anchor">{send.menu({ notes: [notes[0]!], all: notes, anchor: document.body, onAct })}</div>;
  }
  render(<Page />);
  const choose = (label: RegExp) => { fireEvent.click(screen.getByRole('button', { name: 'More actions for Quote 1' })); fireEvent.click(screen.getByRole('menuitem', { name: label })); };
  return { get send() { return send; }, open, notes, onAct, choose };
}

it('opens the chosen thread and hands the annotations over once its composer is there', () => {
  const page = setup();
  page.choose(/Send all 2/);
  expect(page.onAct).toHaveBeenCalledOnce();
  expect(page.send.choosing).toMatchObject({ anchor: document.body });
  act(() => page.send.choose(here));
  expect(page.send.choosing).toBeNull();
  expect(page.open).toHaveBeenCalledWith(here);
  const there = target();
  act(() => page.send.connect('device', 'other', there.scope));
  // The thread is still loading: they stay where they are.
  expect(there.insert).not.toHaveBeenCalled();
  expect(page.notes[0]!.remove).not.toHaveBeenCalled();
  act(() => there.scope.notes.connect(true));
  // Its turns are not that thread's; the same workspace keeps the short path.
  expect(there.insert.mock.calls).toEqual([
    [expect.objectContaining({ path: 'src/a.ts', comment: 'why?', turn: null, turnId: null, itemId: null })],
    [{ text: 'an answer', from: 'assistant', turn: null, turnId: null, itemId: null }],
  ]);
  expect(page.notes.every((item) => item.remove.mock.calls.length === 1)).toBe(true);
  act(() => { there.scope.notes.connect(false); there.scope.notes.connect(true); });
  expect(there.insert).toHaveBeenCalledTimes(2);
});

it('sends one alone, with its full path when the thread is in another workspace', () => {
  const page = setup();
  page.choose(/^Send to another thread/);
  const there = target();
  there.scope.notes.connect(true);
  act(() => page.send.connect('device', 'far', there.scope));
  act(() => page.send.choose({ deviceId: 'device', workspaceId: 'docs', threadId: 'far', title: 'Far' }));
  expect(there.insert.mock.calls).toEqual([[expect.objectContaining({ path: '/code/shop/src/a.ts' })]]);
  expect(page.notes[0]!.remove).toHaveBeenCalledOnce();
  expect(page.notes[1]!.remove).not.toHaveBeenCalled();
});

it('leaves them here when another thread opens, or that one only much later', () => {
  vi.useFakeTimers();
  const page = setup();
  page.choose(/^Send to another thread/);
  act(() => page.send.choose(here));
  const other = target();
  other.scope.notes.connect(true);
  act(() => page.send.connect('device', 'someone-else', other.scope));
  expect(other.insert).not.toHaveBeenCalled();
  vi.advanceTimersByTime(61_000);
  const late = target();
  late.scope.notes.connect(true);
  act(() => page.send.connect('device', 'other', late.scope));
  expect(late.insert).not.toHaveBeenCalled();
  expect(page.notes[0]!.remove).not.toHaveBeenCalled();
});
