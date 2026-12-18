import { act, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { AppShellNavContext, setHostPlatform, type AppShellNavContextValue } from '@pockymoe/thread-ui';
import { setLocale, translate } from '@pockymoe/thread-ui/i18n';
import { ComposerShortcutSettings } from './ComposerShortcutSettings';

beforeEach(() => setLocale('en'));
afterEach(() => setHostPlatform(null));

// docs/ui-principles.md §19: the keys are written as this platform has them.
it('names Ctrl on Windows and Linux and says a Mac uses ⌘', () => {
  setHostPlatform('win32');
  render(<ComposerShortcutSettings />);
  expect(screen.getByRole('radio', { name: /^Ctrl\+Enter to send/ })).toBeInTheDocument();
  expect(screen.getByText('Enter inserts a new line. Ctrl+Shift+Enter sends directly as steer.')).toBeInTheDocument();
  expect(screen.getByText('Shift+Enter inserts a new line. Ctrl+Enter sends directly as steer.')).toBeInTheDocument();
  expect(screen.getByText(/On a Mac, ⌘ takes the place of Ctrl\.$/)).toBeInTheDocument();
});

it('names ⌘ on a Mac and says Ctrl works too', () => {
  setHostPlatform('darwin');
  render(<ComposerShortcutSettings />);
  expect(screen.getByRole('radio', { name: /^⌘Enter to send/ })).toBeInTheDocument();
  expect(screen.getByText('Enter inserts a new line. ⇧⌘Enter sends directly as steer.')).toBeInTheDocument();
  expect(screen.getByText('⇧Enter inserts a new line. ⌘Enter sends directly as steer.')).toBeInTheDocument();
  expect(screen.getByText(/Ctrl works in place of ⌘ too\.$/)).toBeInTheDocument();
  expect(screen.queryByText(/Ctrl\+Enter/)).toBeNull();
});

it('confirms an account save in place and then gives the line back to the hint', async () => {
  vi.useFakeTimers();
  try {
    const base = { sendShortcut: 'enter' as const, sendShortcutScope: 'account' as const, setSendShortcut: async () => {}, sendShortcutLoading: false, sendShortcutError: null };
    const view = (saving: boolean) => (
      <AppShellNavContext.Provider value={{ ...base, sendShortcutSaving: saving } as unknown as AppShellNavContextValue}>
        <ComposerShortcutSettings />
      </AppShellNavContext.Provider>
    );
    const { rerender } = render(view(false));
    const hint = translate('settings.steerDeliversToTheRunningTurnImmediately');
    rerender(view(true));
    expect(screen.getByRole('status')).toHaveTextContent(translate('settings.saving'));
    rerender(view(false));
    // Saved is a state, not help: a pack that hides hints still shows it.
    expect(screen.getByRole('status')).toHaveTextContent('Saved');
    expect(screen.getByRole('status')).not.toHaveClass('settings-hint');
    act(() => { vi.advanceTimersByTime(4000); });
    expect(screen.getByRole('status')).toHaveTextContent(hint);
  } finally {
    vi.useRealTimers();
  }
});

// §11: a failed first read is not "Loading…" forever; the choices stay locked and Retry reads again.
it('says the account choice was not read, locks the choices and retries the read', async () => {
  const refresh = vi.fn(async () => {});
  render(
    <AppShellNavContext.Provider value={{
      sendShortcut: 'ctrlEnter', sendShortcutScope: 'account', setSendShortcut: async () => {},
      sendShortcutLoading: false, sendShortcutSaving: false, sendShortcutError: 'Relay unreachable',
      sendShortcutUnread: true, refreshSendShortcut: refresh,
    } as unknown as AppShellNavContextValue}>
      <ComposerShortcutSettings />
    </AppShellNavContext.Provider>,
  );
  expect(screen.getByRole('status')).toHaveTextContent("Couldn't read your account's choice.");
  expect(screen.getByRole('status')).not.toHaveTextContent(translate('settings.loading'));
  expect(screen.getByRole('status')).not.toHaveClass('settings-hint');
  for (const radio of screen.getAllByRole('radio')) expect(radio).toBeDisabled();
  act(() => { screen.getByRole('button', { expanded: false }).click(); });
  const retry = await screen.findByRole('button', { name: translate('settings.retry') });
  act(() => { retry.click(); });
  expect(refresh).toHaveBeenCalledTimes(1);
});
