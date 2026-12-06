import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { QuickAskPanel } from './QuickAskPanel';
import type { QuickAskEntry } from '../pages/useQuickAsk';

const entry = (patch: Partial<QuickAskEntry>): QuickAskEntry => ({
  id: 'e1', quote: null, text: 'Which codeword?', question: 'Which codeword?', answer: null, error: null, pending: false, refusedTools: 0, ...patch,
});

function renderPanel(props: Partial<Parameters<typeof QuickAskPanel>[0]> = {}) {
  const calls = { ask: vi.fn(), retry: vi.fn(), close: vi.fn(), side: vi.fn(), removeQuote: vi.fn() };
  render(<QuickAskPanel entries={[]} quote={null} conversation={() => null} sendShortcut="enter"
    onAsk={calls.ask} onRetry={calls.retry} onRemoveQuote={calls.removeQuote} onClose={calls.close} onToSideChat={calls.side} {...props} />);
  return calls;
}

describe('QuickAskPanel', () => {
  beforeEach(() => setLocale('en', false));
  afterEach(() => vi.unstubAllGlobals());

  it('says the answer stays out of the thread, sends with the account key and starts in the question', () => {
    const calls = renderPanel({ quote: { text: 'a queue per device', from: 'assistant', turn: 3, turnId: 't3', itemId: 'a3' } });
    expect(screen.getByRole('dialog', { name: 'Ask aside' })).toBeTruthy();
    expect(screen.getByText('Answered from this thread’s context, not added to it')).toBeTruthy();
    expect(screen.getByLabelText('Quoted passage').textContent).toBe('a queue per device');
    const input = screen.getByRole('textbox', { name: 'Ask aside' });
    expect(document.activeElement).toBe(input);
    fireEvent.change(input, { target: { value: 'why?' } });
    fireEvent.keyDown(input, { key: 'Enter', shiftKey: true });
    expect(calls.ask).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(calls.ask).toHaveBeenCalledWith('why?');
    fireEvent.click(screen.getByRole('button', { name: 'Remove quote' }));
    expect(calls.removeQuote).toHaveBeenCalled();
  });

  it('turns into a side chat only once something was answered, and closes with Esc', () => {
    const pending = renderPanel({ entries: [entry({ pending: true })] });
    expect(screen.getByRole('status').textContent).toContain('Answering…');
    expect((screen.getByRole('button', { name: 'Continue in side chat' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(pending.close).toHaveBeenCalled();
  });

  it('shows the answer with its copy button and hands the exchanges to a side chat', () => {
    const calls = renderPanel({ entries: [entry({ answer: '**MAPLE38**' })] });
    expect(screen.getByText('MAPLE38').tagName).toBe('STRONG');
    expect(screen.getByRole('button', { name: 'Copy answer' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Continue in side chat' }));
    expect(calls.side).toHaveBeenCalled();
  });

  it('keeps a failure in place with Retry and explains a refused tool', () => {
    const calls = renderPanel({ entries: [entry({ error: 'session busy' }), entry({ id: 'e2', refusedTools: 1 })] });
    expect(screen.getAllByText('No answer').length).toBe(1);
    expect(screen.getByText(/wanted to look something up/)).toBeTruthy();
    fireEvent.click(document.querySelector<HTMLButtonElement>('.error-mark')!);
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(calls.retry).toHaveBeenCalledWith('e1');
  });

  it('has no side chat button where side chats are not offered', () => {
    renderPanel({ onToSideChat: undefined, entries: [entry({ answer: 'ok' })] });
    expect(screen.queryByRole('button', { name: 'Continue in side chat' })).toBeNull();
  });
});
