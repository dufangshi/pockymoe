import { useRef, useState, type ReactNode } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ConfirmDialog as SharedConfirmDialog, confirmAsync, inPromptLayer, useModalFocus, useSheetViewport } from '@pockymoe/thread-ui';
import { setLocale, translate } from '@pockymoe/thread-ui/i18n';
import { AccountUnlockPrompt } from './AccountUnlockPrompt';
import { ConfirmDialog } from './ConfirmDialog';
import { FormDialog } from './FormDialog';
import { ACCOUNT_UNLOCK_REQUEST } from '../lib/accountVaultState';

// The prompt layer (docs/ui-principles.md §4): a window that an action already
// running waits for is above the busy window that started it, takes focus and
// keys, and cancelling it gives the busy window back with the reason.

const state = vi.hoisted(() => ({ unlock: vi.fn() }));
vi.mock('../lib/accountVault', () => ({ currentBrowser: vi.fn(), requireUnlock: vi.fn() }));
vi.mock('../lib/accountVaultState', () => ({ ACCOUNT_UNLOCK_REQUEST: 'pockymoe-account-unlock-request', BROWSER_REMOVED: 'pockymoe-browser-removed',
  unlockAccount: state.unlock, registerBrowser: vi.fn().mockResolvedValue({}),
  AccountTrustError: class extends Error { constructor(public code: string) { super(code === 'accountUnlockCancelled' ? 'The account remains locked.' : code); } },
}));
vi.mock('../lib/accountAuth', () => ({ isOAuthAccount: vi.fn().mockResolvedValue(false), accountSessionState: vi.fn().mockResolvedValue({ mode: 'account', hasVault: true, recovery: false }) }));
vi.mock('../lib/api', () => ({ relayLogout: vi.fn(), fetchRelayPortal: vi.fn().mockResolvedValue({ devices: [], sharedWithMe: [], sharedByMe: [] }) }));
vi.mock('../lib/relayTransportCrypto', () => ({ clearTransportKeyCache: vi.fn() }));
vi.mock('../lib/relayTransport', () => ({ probeDeviceEncryption: vi.fn(), getTransportStatus: () => ({ state: 'encrypted' }) }));

beforeEach(() => { setLocale('en'); state.unlock.mockReset().mockResolvedValue({}); });
afterEach(() => { cleanup(); document.querySelectorAll('[data-confirm-dialog]').forEach(el => el.remove()); });

/** What requireUnlock does when the account is locked. */
const requireUnlock = () => new Promise((resolve, reject) =>
  window.dispatchEvent(new CustomEvent(ACCOUNT_UNLOCK_REQUEST, { detail: { reason: 'revoke', resolve, reject } })));

/** An action that turns its window busy, then waits for the unlock. */
function useAction(onDone: () => void) {
  const [busy, setBusy] = useState(false), [error, setError] = useState<string | null>(null);
  const run = async () => {
    setBusy(true); setError(null);
    try { await requireUnlock(); onDone(); } catch (caught) { setError((caught as Error).message); } finally { setBusy(false); }
  };
  return { busy, error, run };
}

function WebConfirm({ onDone }: { onDone: () => void }) {
  const { busy, error, run } = useAction(onDone);
  return <ConfirmDialog open title="Remove device" description="Remove ubuntu?" confirmLabel="Remove device" busyLabel="Removing…" busy={busy} error={error} onCancel={() => {}} onConfirm={run} />;
}
function SharedConfirm({ onDone }: { onDone: () => void }) {
  const { busy, error, run } = useAction(onDone);
  return <SharedConfirmDialog open title="Remove device" description="Remove ubuntu?" confirmLabel="Remove device" busyLabel="Removing…" busy={busy} error={error} onCancel={() => {}} onConfirm={run} />;
}
function SecondaryForm({ onDone }: { onDone: () => void }) {
  const { busy, error, run } = useAction(onDone);
  return <FormDialog secondary title="Remove device" onClose={() => {}} busy={busy}>
    <button disabled={busy} onClick={() => void run()}>{busy ? 'Removing…' : 'Remove device'}</button>
    {error ? <p role="alert">{error}</p> : null}
  </FormDialog>;
}
/** A phone bottom sheet as the app draws them: modal focus, visual viewport, Esc closes. */
function Sheet({ onDone }: { onDone: () => void }) {
  const { busy, error, run } = useAction(onDone);
  const sheet = useRef<HTMLElement>(null), close = vi.fn();
  useModalFocus(sheet, true, busy ? undefined : close);
  const style = useSheetViewport(true);
  return <section ref={sheet} role="dialog" aria-modal aria-label="Remove device" style={style}>
    <button disabled={busy} onClick={() => void run()}>{busy ? 'Removing…' : 'Remove device'}</button>
    {error ? <p role="alert">{error}</p> : null}
  </section>;
}

const cases: [string, (props: { onDone: () => void }) => ReactNode][] = [
  ['the Web confirmation', WebConfirm],
  ['the shared confirmation', SharedConfirm],
  ['a secondary form window', SecondaryForm],
  ['a phone sheet', Sheet],
];

async function startAction() {
  const waiting = screen.getByRole('dialog', { name: 'Remove device' });
  fireEvent.click(within(waiting).getByRole('button', { name: 'Remove device' }));
  const prompt = await screen.findByRole('dialog', { name: translate('auth.ui.confirmTitle') });
  const password = within(prompt).getByLabelText(translate('auth.password'));
  return { waiting, prompt, password };
}

describe.each(cases)('an unlock awaited from %s', (_name, Waiting) => {
  it('opens on top with focus, and the password finishes the action', async () => {
    const done = vi.fn();
    render(<><Waiting onDone={done} /><AccountUnlockPrompt /></>);
    const { waiting, prompt, password } = await startAction();
    // Hidden from assistive tech under the modal prompt, and busy.
    expect(within(waiting).getByRole('button', { name: 'Removing…', hidden: true })).toBeDisabled();
    // Drawn in the prompt layer, which is above every window's z-index (the
    // browser check covers the top layer and elementFromPoint).
    expect(inPromptLayer(prompt)).toBe(true);
    expect(inPromptLayer(waiting)).toBe(false);
    const layer = prompt.closest<HTMLElement>('[data-prompt-layer]')!;
    expect(Number(layer.style.zIndex)).toBeGreaterThan(1400);
    await waitFor(() => expect(password).toHaveFocus());
    // The busy window under it leaves Tab alone.
    fireEvent.keyDown(password, { key: 'Tab' });
    expect(password).toHaveFocus();
    fireEvent.change(password, { target: { value: 'local password' } });
    fireEvent.click(within(prompt).getByRole('button', { name: translate('auth.ui.unlock') }));
    await waitFor(() => expect(done).toHaveBeenCalledTimes(1));
    expect(state.unlock).toHaveBeenCalledWith('local password', false);
    await waitFor(() => expect(screen.queryByRole('dialog', { name: translate('auth.ui.confirmTitle') })).toBeNull());
  });

  it('Esc cancels the unlock, and the waiting window is usable again with the reason', async () => {
    const done = vi.fn();
    render(<><Waiting onDone={done} /><AccountUnlockPrompt /></>);
    const { waiting, password } = await startAction();
    await waitFor(() => expect(password).toHaveFocus());
    fireEvent.keyDown(password, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog', { name: translate('auth.ui.confirmTitle') })).toBeNull());
    await waitFor(() => expect(within(waiting).getByRole('button', { name: 'Remove device' })).toBeEnabled());
    expect(done).not.toHaveBeenCalled();
    // The reason: an ErrorMark in the confirmations, a line in the others.
    const reason = within(waiting).queryByRole('alert') ?? within(waiting).getByRole('button', { name: translate('common.whyFailed') });
    expect(reason).toBeTruthy();
  });
});

it('takes focus and Esc back from a window that opened after it', async () => {
  const later = vi.fn();
  function Late() {
    const [open, setOpen] = useState(false);
    return <>
      <button onClick={() => setOpen(true)}>Open late</button>
      {open ? <FormDialog title="Late window" onClose={later}><button>Inside late</button></FormDialog> : null}
    </>;
  }
  render(<><Late /><AccountUnlockPrompt /></>);
  const reject = vi.fn();
  act(() => { window.dispatchEvent(new CustomEvent(ACCOUNT_UNLOCK_REQUEST, { detail: { reason: 'revoke', resolve: vi.fn(), reject } })); });
  await screen.findByLabelText(translate('auth.password'));
  // Something under the prompt opens a window (a refresh, a shortcut).
  act(() => { fireEvent.click(screen.getByRole('button', { name: 'Open late', hidden: true })); });
  await screen.findByRole('dialog', { name: 'Late window', hidden: true });
  const password = await screen.findByLabelText(translate('auth.password'));
  await waitFor(() => expect(inPromptLayer(document.activeElement)).toBe(true));
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  await waitFor(() => expect(reject).toHaveBeenCalledWith(expect.objectContaining({ code: 'accountUnlockCancelled' })));
  expect(later).not.toHaveBeenCalled();
});

it('confirmAsync asked from a busy confirmation is above it and answers on Esc', async () => {
  const answer = vi.fn();
  function Busy() {
    return <SharedConfirmDialog open busy title="Remove device" description="Remove ubuntu?" onCancel={() => {}} onConfirm={() => {}} />;
  }
  render(<Busy />);
  act(() => { void confirmAsync({ title: 'Discard changes', description: 'Discard?', confirmLabel: 'Discard' }).then(answer); });
  const asked = await screen.findByRole('dialog', { name: 'Discard changes' });
  expect(inPromptLayer(asked)).toBe(true);
  await waitFor(() => expect(asked.contains(document.activeElement)).toBe(true));
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  await waitFor(() => expect(answer).toHaveBeenCalledWith(false));
  expect(screen.getByRole('dialog', { name: 'Remove device' })).toBeVisible();
});
