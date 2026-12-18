import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import {
  fetchComposerPreferences,
  saveComposerPreferences,
} from './composerPreferences';
import { useComposerPreferences } from './useComposerPreferences';

vi.mock('./api', () => ({ relayModeActive: () => true }));
vi.mock('./composerPreferences', () => ({
  fetchComposerPreferences: vi.fn(),
  saveComposerPreferences: vi.fn(),
}));
afterEach(() => vi.resetAllMocks());

it('loads the account shortcut and refreshes it when returning from another browser', async () => {
  vi.mocked(fetchComposerPreferences)
    .mockResolvedValueOnce({ sendShortcut: 'enter' })
    .mockResolvedValue({ sendShortcut: 'ctrlEnter' });
  const hook = renderHook(useComposerPreferences);
  await waitFor(() => expect(hook.result.current.sendShortcut).toBe('enter'));
  act(() => window.dispatchEvent(new Event('focus')));
  await waitFor(() =>
    expect(hook.result.current.sendShortcut).toBe('ctrlEnter'),
  );
});

it('retains the saved shortcut and reports a failed account update', async () => {
  vi.mocked(fetchComposerPreferences).mockResolvedValue({
    sendShortcut: 'ctrlEnter',
  });
  vi.mocked(saveComposerPreferences).mockRejectedValue(
    new Error('Save failed'),
  );
  const hook = renderHook(useComposerPreferences);
  await waitFor(() =>
    expect(hook.result.current.sendShortcutLoading).toBe(false),
  );
  await act(() => hook.result.current.setSendShortcut!('enter'));
  expect(hook.result.current.sendShortcut).toBe('ctrlEnter');
  expect(hook.result.current.sendShortcutError).toBe('Save failed');
  expect(hook.result.current.sendShortcutSaving).toBe(false);
});

it('does not let a stale load overwrite a newer account save', async () => {
  let finish!: (value: { sendShortcut: 'ctrlEnter' }) => void;
  vi.mocked(fetchComposerPreferences)
    .mockResolvedValueOnce({ sendShortcut: 'ctrlEnter' })
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
  vi.mocked(saveComposerPreferences).mockResolvedValue({
    sendShortcut: 'enter',
  });
  const hook = renderHook(useComposerPreferences);
  await waitFor(() =>
    expect(hook.result.current.sendShortcutLoading).toBe(false),
  );
  act(() => window.dispatchEvent(new Event('focus')));
  await act(() => hook.result.current.setSendShortcut!('enter'));
  await act(async () => finish({ sendShortcut: 'ctrlEnter' }));
  expect(hook.result.current.sendShortcut).toBe('enter');
  expect(hook.result.current.sendShortcutLoading).toBe(false);
});

it('moves the choice at once while an account save runs and puts it back when refused', async () => {
  vi.mocked(fetchComposerPreferences).mockResolvedValue({ sendShortcut: 'ctrlEnter' });
  let refuse!: (error: Error) => void;
  vi.mocked(saveComposerPreferences).mockImplementation(
    () => new Promise((_, reject) => { refuse = reject; }),
  );
  const hook = renderHook(useComposerPreferences);
  await waitFor(() => expect(hook.result.current.sendShortcutLoading).toBe(false));
  let pending!: Promise<void>;
  act(() => { pending = hook.result.current.setSendShortcut!('enter'); });
  expect(hook.result.current.sendShortcut).toBe('enter');
  expect(hook.result.current.sendShortcutSaving).toBe(true);
  await act(async () => { refuse(new Error('Save failed')); await pending; });
  expect(hook.result.current.sendShortcut).toBe('ctrlEnter');
  expect(hook.result.current.sendShortcutError).toBe('Save failed');
});

it('refreshes on focus without holding the loaded choices as loading', async () => {
  let finish!: (value: { sendShortcut: 'enter' }) => void;
  vi.mocked(fetchComposerPreferences)
    .mockResolvedValueOnce({ sendShortcut: 'ctrlEnter' })
    .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
  const hook = renderHook(useComposerPreferences);
  await waitFor(() => expect(hook.result.current.sendShortcutLoading).toBe(false));
  act(() => window.dispatchEvent(new Event('focus')));
  // A background read never greys the choices out or swaps the hint for "Loading…".
  expect(hook.result.current.sendShortcutLoading).toBe(false);
  await act(async () => finish({ sendShortcut: 'enter' }));
  expect(hook.result.current.sendShortcut).toBe('enter');
});

it('leaves a failed first read waiting for Retry, then shows loading again and reads it', async () => {
  let finish!: (value: { sendShortcut: 'enter' }) => void;
  vi.mocked(fetchComposerPreferences)
    .mockRejectedValueOnce(new Error('Relay unreachable'))
    .mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
  const hook = renderHook(useComposerPreferences);
  await waitFor(() => expect(hook.result.current.sendShortcutError).toBe('Relay unreachable'));
  // Not "Loading…" forever: the read failed and waits for Retry.
  expect(hook.result.current.sendShortcutLoading).toBe(false);
  expect(hook.result.current.sendShortcutUnread).toBe(true);
  // Account mode (signed in through the relay) has refreshSendShortcut.
  act(() => { void (hook.result.current as { refreshSendShortcut: () => Promise<void> }).refreshSendShortcut(); });
  // The retry clears the old failure while it reads.
  expect(hook.result.current.sendShortcutError).toBeNull();
  expect(hook.result.current.sendShortcutLoading).toBe(true);
  expect(hook.result.current.sendShortcutUnread).toBe(false);
  await act(async () => { finish({ sendShortcut: 'enter' }); });
  expect(hook.result.current.sendShortcut).toBe('enter');
  expect(hook.result.current.sendShortcutLoading).toBe(false);
  expect(hook.result.current.sendShortcutUnread).toBe(false);
});
