import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { QuickAskConversationDto, QuickAskExchangeDto } from '@pockymoe/shared';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { QuickAskPanel, type QuickAskPanelState } from './QuickAskPanel';
import { QUICK_ASK_DRAFT } from '../pages/useQuickAsk';

const confirm = vi.hoisted(() => vi.fn(async () => true));
vi.mock('@pockymoe/thread-ui', async original => ({
  ...(await original<typeof import('@pockymoe/thread-ui')>()),
  confirmAsync: confirm,
}));

const exchange = (patch: Partial<QuickAskExchangeDto> = {}): QuickAskExchangeDto => ({
  id: 'x1', conversationId: 'c1', seq: 1, text: 'Which codeword?', question: 'Which codeword?', answer: '', status: 'answered',
  meta: { refusedTools: 0, parentRunning: false }, createdAt: '2026-12-08T00:00:00Z', ...patch,
});
const conversation = (patch: Partial<QuickAskConversationDto> = {}): QuickAskConversationDto => ({
  id: 'c1', title: null, createdAt: '', updatedAt: '', exchanges: [], ...patch,
});

function renderPanel(patch: Partial<QuickAskPanelState> = {}, side: ((id: string) => void) | null = vi.fn()) {
  const state: QuickAskPanelState = {
    conversations: [], activeId: QUICK_ASK_DRAFT, quote: null, sending: false, loadError: null, actionError: null,
    unread: () => false,
    ask: vi.fn(), retry: vi.fn(), stop: vi.fn(), rename: vi.fn(async () => {}), remove: vi.fn(async () => {}), clear: vi.fn(async () => {}),
    refresh: vi.fn(), select: vi.fn(), newConversation: vi.fn(), removeQuote: vi.fn(), close: vi.fn(),
    ...patch,
  };
  render(<QuickAskPanel state={state} conversation={() => null} sendShortcut="enter" {...(side ? { onToSideChat: side } : {})} />);
  return { state, side };
}

describe('QuickAskPanel', () => {
  beforeEach(() => { setLocale('en', false); confirm.mockClear(); });

  it('says the answer stays out of the thread, sends with the account key and starts in the question', () => {
    const { state } = renderPanel({ quote: { text: 'a queue per device', from: 'assistant', turn: 3, turnId: 't3', itemId: 'a3' } });
    expect(screen.getByRole('dialog', { name: 'Ask aside' })).toBeTruthy();
    expect(screen.getByText('Answered from this thread’s context, not added to it')).toBeTruthy();
    expect(screen.getByLabelText('Quoted passage').textContent).toBe('a queue per device');
    expect(screen.queryByRole('tablist')).toBeNull();
    const input = screen.getByRole('textbox', { name: 'Ask aside' });
    expect(document.activeElement).toBe(input);
    fireEvent.change(input, { target: { value: 'why?' } });
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    expect(state.ask).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(state.ask).toHaveBeenCalledWith('why?');
    fireEvent.click(screen.getByRole('button', { name: 'Remove quote' }));
    expect(state.removeQuote).toHaveBeenCalled();
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(state.close).toHaveBeenCalled();
  });

  it('streams an answer with what it is doing and a Stop in place of Ask', () => {
    const running = exchange({ status: 'answering', phase: 'writing', answer: 'MAPLE', streamSeq: 2 });
    const { state, side } = renderPanel({ conversations: [conversation({ exchanges: [running] })], activeId: 'c1' });
    expect(screen.getByRole('status').textContent).toContain('Answering…');
    expect(screen.getByText('MAPLE')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Ask' })).toBeNull();
    expect((screen.getByRole('button', { name: 'Continue in side chat' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getAllByRole('button', { name: 'Stop' })[0]!);
    expect(state.stop).toHaveBeenCalledWith('c1', 'x1');
    expect(side).not.toHaveBeenCalled();
  });

  it('shows who answered under each answer and hands the conversation to a side chat', () => {
    const answered = exchange({ answer: '**MAPLE38**', meta: {
      refusedTools: 0, parentRunning: false, harness: 'deepseek', model: 'claude-opus-5-5', effort: 'high', upstream: 'lab-d1', seconds: 3.24,
      usage: { requests: 1, inputTokens: 1000, cachedInputTokens: 980, cacheWriteInputTokens: 0, outputTokens: 12 },
    } });
    const { side } = renderPanel({ conversations: [conversation({ exchanges: [answered] })], activeId: 'c1' });
    expect(screen.getByText('MAPLE38').tagName).toBe('STRONG');
    expect(screen.getByRole('button', { name: 'Copy answer' })).toBeTruthy();
    const footer = screen.getByTestId('quick-ask-footer');
    expect(footer.textContent).toContain('opus 5.5');
    expect(footer.textContent).toContain('via lab-d1');
    expect(footer.textContent).toContain('3.2 s');
    expect(footer.textContent).toContain('98% cached');
    fireEvent.click(screen.getByRole('button', { name: 'Continue in side chat' }));
    expect(side).toHaveBeenCalledWith('c1');
  });

  it('keeps a failure with its reason and Retry, says when stopped, and explains a refused tool', () => {
    const { state } = renderPanel({ conversations: [conversation({ exchanges: [
      exchange({ status: 'failed', errorClass: 'model', error: 'model: API Error: 529 overloaded' }),
      exchange({ id: 'x2', seq: 2, status: 'stopped', answer: 'Half' }),
      exchange({ id: 'x3', seq: 3, meta: { refusedTools: 1, parentRunning: false } }),
    ] })], activeId: 'c1' });
    expect(screen.getByText('The model service returned an error')).toBeTruthy();
    expect(screen.getByText('Stopped')).toBeTruthy();
    expect(screen.getByText(/wanted to look something up/)).toBeTruthy();
    fireEvent.click(document.querySelector<HTMLButtonElement>('.error-mark')!);
    expect(screen.getByText('model: API Error: 529 overloaded')).toBeTruthy();
    // The bubble's Retry (drawn at the page root) and the stopped answer's.
    fireEvent.click(document.querySelector<HTMLButtonElement>('.error-mark-bubble button')!);
    expect(state.retry).toHaveBeenCalledWith('c1', 'x1');
    fireEvent.click(screen.getAllByRole('button', { name: 'Retry' })[0]!);
    expect(state.retry).toHaveBeenLastCalledWith('c1', 'x2');
  });

  it('keeps conversations in tabs: switch, new, and close after confirming one with content', async () => {
    const { state } = renderPanel({
      conversations: [conversation({ exchanges: [exchange({ answer: 'one' })] }), conversation({ id: 'c2', title: 'Ports' }), conversation({ id: 'c3', exchanges: [exchange({ id: 'z', conversationId: 'c3', status: 'answering' })] })],
      activeId: 'c1',
      unread: item => item.id === 'c2',
    });
    const tabs = screen.getAllByRole('tab');
    expect(tabs.map(tab => tab.textContent)).toEqual(['Aside 1', 'Ports', 'Aside 3']);
    expect(tabs[0]!.getAttribute('aria-selected')).toBe('true');
    expect(tabs[1]!.querySelector('[data-status="unread"]')).toBeTruthy();
    expect(tabs[2]!.querySelector('[data-status="running"]')).toBeTruthy();
    fireEvent.click(tabs[1]!);
    expect(state.select).toHaveBeenCalledWith('c2');
    fireEvent.click(screen.getByRole('button', { name: 'New aside' }));
    expect(state.newConversation).toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Close aside: Ports' }));
    await waitFor(() => expect(state.remove).toHaveBeenCalledWith('c2'));
    expect(confirm).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: 'Close aside: Aside 1' }));
    await waitFor(() => expect(state.remove).toHaveBeenCalledWith('c1'));
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ title: 'Close this aside?', tone: 'danger' }));
  });

  it('renames from the menu and has no side chat where side chats are not offered', async () => {
    const { state } = renderPanel({ conversations: [conversation({ exchanges: [exchange({ answer: 'ok' })] })], activeId: 'c1' }, null);
    expect(screen.queryByRole('button', { name: 'Continue in side chat' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'More actions for Aside 1' }));
    expect(screen.queryByRole('menuitem', { name: 'Continue in side chat' })).toBeNull();
    fireEvent.click(screen.getByRole('menuitem', { name: 'Rename…' }));
    const field = await screen.findByRole('textbox', { name: 'Aside name' });
    fireEvent.change(field, { target: { value: 'Retries' } });
    fireEvent.keyDown(field, { key: 'Enter' });
    expect(state.rename).toHaveBeenCalledWith('c1', 'Retries');
  });
});
