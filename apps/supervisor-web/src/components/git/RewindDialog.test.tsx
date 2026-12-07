import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { gitWrite } from '../../lib/gitApi';
import { RewindDialog } from './RewindDialog';
vi.mock('../../lib/gitApi', () => ({ gitWrite: vi.fn() }));

beforeEach(() => { vi.mocked(gitWrite).mockReset(); setLocale('en'); });

it('confirms once, rewinds the conversation only and returns the prompt', async () => {
  vi.mocked(gitWrite).mockResolvedValueOnce({ prompt: { text: 'Fix the parser', attachments: [] } });
  const restored = vi.fn(), close = vi.fn();
  render(<RewindDialog threadId="t" turnId="one" onClose={close} onRestored={restored} />);
  const dialog = screen.getByRole('dialog', { name: 'Edit from here?' });
  expect(dialog).toHaveTextContent('Pushes, messages and delegates are not undone.');
  // Nothing is asked before the reader confirms; focus starts on Cancel.
  expect(gitWrite).not.toHaveBeenCalled();
  await waitFor(() => expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus());
  fireEvent.click(screen.getByRole('button', { name: 'Edit from here' }));
  await waitFor(() => expect(restored).toHaveBeenCalledWith({ text: 'Fix the parser', attachments: [] }));
  expect(gitWrite).toHaveBeenCalledWith('t', 'rewind', { turnId: 'one' }, undefined);
  expect(close).toHaveBeenCalledOnce();
});

it('names the replaced draft and the discarded queue, and discards it on confirm', async () => {
  vi.mocked(gitWrite).mockResolvedValueOnce({ prompt: { text: 'again', attachments: [] } });
  render(<RewindDialog threadId="t" turnId="two" deviceId="d" hasDraft hasQueuedPrompts onClose={() => {}} onRestored={() => {}} />);
  const dialog = screen.getByRole('dialog');
  expect(dialog).toHaveTextContent('It replaces your current draft.');
  expect(dialog).toHaveTextContent('Queued messages are discarded.');
  fireEvent.click(screen.getByRole('button', { name: 'Edit from here' }));
  await waitFor(() => expect(gitWrite).toHaveBeenCalledWith('t', 'rewind', { turnId: 'two', dropQueued: true }, 'd'));
});

it('keeps the window open with the reason when the rewind fails', async () => {
  vi.mocked(gitWrite).mockRejectedValueOnce(new Error('conflict: thread is running'));
  const close = vi.fn();
  render(<RewindDialog threadId="t" turnId="one" onClose={close} onRestored={() => {}} />);
  fireEvent.click(screen.getByRole('button', { name: 'Edit from here' }));
  await screen.findByRole('button', { name: /why it failed/i });
  expect(close).not.toHaveBeenCalled();
  expect(screen.getByRole('button', { name: 'Edit from here' })).toBeEnabled();
});

it('speaks the reader’s language', () => {
  setLocale('zh-CN');
  render(<RewindDialog threadId="t" turnId="one" onClose={() => {}} onRestored={() => {}} />);
  expect(screen.getByRole('dialog', { name: '从这里编辑？' })).toBeInTheDocument();
  expect(screen.getByRole('button', { name: '从这里编辑' })).toBeInTheDocument();
});
