import { render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { setLocale, translate } from '@pockymoe/thread-ui/i18n';
import { RelayNotifications } from './RelayNotifications';

const push = vi.hoisted(() => ({ supported: true }));
vi.mock('../lib/relayPush', () => ({
  loadPushSettings: vi.fn(async () => ({ publicKey: 'k', subscriptionIds: [], scope: '/' })),
  pushSupported: () => push.supported,
  currentPushSubscription: vi.fn(async () => null),
  subscriptionId: vi.fn(),
  enablePush: vi.fn(),
  disablePush: vi.fn(),
}));
vi.mock('../lib/api', () => ({ fetchRelaySession: vi.fn() }));

beforeEach(() => { setLocale('en', false); push.supported = true; });
afterEach(() => vi.unstubAllGlobals());

it('keeps Enable in place but disabled, with the reason behind a mark, when the browser blocked notifications', async () => {
  vi.stubGlobal('Notification', { permission: 'denied' });
  render(<RelayNotifications />);
  const enable = screen.getByRole('button', { name: translate('workbench.enableNotifications') });
  await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent(translate('workbench.disabledInThisBrowser')));
  expect(enable).toBeDisabled();
  // §11: the reason sits behind an unavailable mark, not as a paragraph under an enabled button.
  expect(screen.queryByText(translate('workbench.notificationsAreBlockedAllowThemInThis'))).toBeNull();
  expect(screen.getByRole('button', { name: translate('common.whyUnavailable') })).toBeVisible();
  // The per-browser scope stays a note that packs cannot hide (§15).
  expect(screen.getByText(translate('workbench.enableSeparatelyInEachBrowserSigningOut'))).toHaveClass('settings-note');
});

it('offers Enable when the browser has not decided yet', async () => {
  vi.stubGlobal('Notification', { permission: 'default' });
  render(<RelayNotifications />);
  const enable = screen.getByRole('button', { name: translate('workbench.enableNotifications') });
  await waitFor(() => expect(enable).toBeEnabled());
});

it('shows a disabled Enable with a mark where Web Push is not available', async () => {
  push.supported = false;
  render(<RelayNotifications />);
  const enable = screen.getByRole('button', { name: translate('workbench.enableNotifications') });
  await waitFor(() => expect(enable).toBeDisabled());
  expect(screen.queryByText(translate('workbench.thisBrowserCannotEnableWebPushHere'))).toBeNull();
  expect(screen.getByRole('button', { name: translate('common.whyUnavailable') })).toBeVisible();
});
