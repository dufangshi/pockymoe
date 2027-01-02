import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { relayModeActive } from '../lib/api';
import { useTabSyncSettings } from '../lib/tabSync';
import { TabSyncSettings } from './TabSyncSettings';

vi.mock('../lib/api', async original => ({ ...await original<typeof import('../lib/api')>(), relayModeActive: vi.fn() }));
vi.mock('../lib/tabSync', () => ({ useTabSyncSettings: vi.fn() }));

type Sync = ReturnType<typeof useTabSyncSettings>;
const hour = 3_600_000;
const layout = (revision: number, count: number) => ({ revision, count, savedAt: new Date(Date.now() - (20 - revision) * hour).toISOString() });
const setMode = vi.fn<Sync['setMode']>();
const history = vi.fn<Sync['history']>();
const restore = vi.fn<Sync['restore']>();
const importLegacy = vi.fn<Sync['importLegacy']>();
const otherBackups = vi.fn<Sync['otherBackups']>();
const importBackup = vi.fn<Sync['importBackup']>();

function sync(over: Partial<Sync> = {}) {
  vi.mocked(useTabSyncSettings).mockReturnValue({ mode: 'shared', status: 'synced', browserId: 'browser', setMode, history, restore, full: false, legacyCount: 0, importLegacy, otherBackups, importBackup, ...over });
}
async function openHistory(title = 'Restore an earlier layout') {
  const details = screen.getByText(title).closest('details')!;
  // jsdom does not open details on a click, but fires toggle once they open.
  await act(async () => {
    details.open = true;
    await new Promise(resolve => details.addEventListener('toggle', resolve, { once: true }));
  });
}
const restoreButtons = () => screen.getAllByRole('button', { name: /^Restore · / });

beforeEach(() => {
  setLocale('en', false);
  vi.mocked(relayModeActive).mockReturnValue(true);
  setMode.mockReset();
  history.mockReset().mockResolvedValue([layout(3, 1), layout(7, 4)]);
  restore.mockReset().mockResolvedValue(undefined);
  importLegacy.mockReset();
  otherBackups.mockReset().mockResolvedValue([{ id: 'old-browser', count: 3, preview: 'Field work, Index' }]);
  importBackup.mockReset().mockResolvedValue(2);
  sync();
});
afterEach(() => { window.history.replaceState(null, '', '/'); });

it('is absent without a relay account, and never starts the sync there', () => {
  vi.mocked(relayModeActive).mockReturnValue(false);
  vi.mocked(useTabSyncSettings).mockClear();
  const { container } = render(<TabSyncSettings />);
  expect(container).toBeEmptyDOMElement();
  expect(useTabSyncSettings).not.toHaveBeenCalled();
});

it('switches between the account\'s tabs and this browser\'s own, and says what each means', () => {
  const view = render(<TabSyncSettings />);
  expect(screen.getByRole('radio', { name: 'All browsers' })).toBeChecked();
  fireEvent.click(screen.getByRole('radio', { name: 'This browser only' }));
  expect(setMode).toHaveBeenCalledExactlyOnceWith('independent');
  sync({ mode: 'independent' });
  view.rerender(<TabSyncSettings />);
  expect(screen.getByRole('radio', { name: 'This browser only' })).toBeChecked();
  expect(screen.getByText(/^Folders still sync everywhere/)).toBeInTheDocument();
});

it.each([['synced', 'Synced'], ['pending', 'Changes waiting to sync'], ['offline', /^Offline\. Changes are kept/], ['loading', /^Reading your account/]] as const)(
  'says when sync is %s', (status, text) => {
    sync({ status });
    render(<TabSyncSettings />);
    expect(screen.getAllByRole('status')[0]).toHaveTextContent(text);
  });

it('locks the choice and hides the history when the relay does not support it', async () => {
  sync({ status: 'unavailable' });
  render(<TabSyncSettings />);
  for (const radio of screen.getAllByRole('radio')) expect(radio).toBeDisabled();
  expect(screen.queryByText('Restore an earlier layout')).toBeNull();
  fireEvent.click(screen.getByRole('button', { expanded: false }));
  expect(await screen.findByText(/does not support tab sync yet/)).toBeInTheDocument();
});

it('reads the history only when opened, newest first', async () => {
  render(<TabSyncSettings />);
  expect(history).not.toHaveBeenCalled();
  await openHistory();
  expect(history).toHaveBeenCalledTimes(1);
  const rows = screen.getAllByRole('listitem');
  expect(rows).toHaveLength(2);
  expect(rows[0]).toHaveTextContent('4 tabs');
  expect(rows[1]).toHaveTextContent(/1 tab$|1 tabRestore$/);
});

it('restores only after the confirmation, which starts on Cancel', async () => {
  render(<TabSyncSettings />);
  await openHistory();
  await act(async () => { fireEvent.click(restoreButtons()[0]!); });
  let dialog = await screen.findByRole('dialog', { name: 'Restore this layout?' });
  expect(dialog).toHaveTextContent(/4 tabs\. Every browser that syncs tabs will switch/);
  expect(within(dialog).getByRole('button', { name: 'Cancel' })).toHaveFocus();
  await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' })); });
  expect(restore).not.toHaveBeenCalled();

  await act(async () => { fireEvent.click(restoreButtons()[0]!); });
  dialog = await screen.findByRole('dialog', { name: 'Restore this layout?' });
  await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Restore' })); });
  expect(restore).toHaveBeenCalledExactlyOnceWith(7);
  expect(await screen.findByText('Layout restored')).toBeInTheDocument();
  expect(history).toHaveBeenCalledTimes(2);
});

it('drops the question when its window closes', async () => {
  const view = render(<TabSyncSettings />);
  await openHistory();
  await act(async () => { fireEvent.click(restoreButtons()[0]!); });
  await screen.findByRole('dialog', { name: 'Restore this layout?' });
  await act(async () => { view.unmount(); });
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(restore).not.toHaveBeenCalled();
});

it.each(['offline', 'pending', 'loading'] as const)('does not restore over changes that are not synced (%s)', async status => {
  sync({ status });
  render(<TabSyncSettings />);
  await openHistory();
  for (const button of restoreButtons()) expect(button).toBeDisabled();
  fireEvent.click(screen.getByRole('button', { expanded: false }));
  expect(await screen.findByText('Available once tabs are synced.')).toBeInTheDocument();
});

it('says a refused restore did not finish, and reads the layouts again', async () => {
  restore.mockRejectedValue(new Error('Tabs changed in another browser'));
  render(<TabSyncSettings />);
  await openHistory();
  await act(async () => { fireEvent.click(restoreButtons()[0]!); });
  const dialog = await screen.findByRole('dialog', { name: 'Restore this layout?' });
  await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Restore' })); });
  expect(await screen.findByText(/^The restore did not finish\./)).toBeInTheDocument();
  expect(screen.queryByText('Layout restored')).toBeNull();
  for (const button of restoreButtons()) expect(button).toBeEnabled();
  // Read again, so the next try is not made from the list that was refused.
  expect(history).toHaveBeenCalledTimes(2);
});

it('retries a history that could not be read', async () => {
  history.mockRejectedValueOnce(new Error('timeout'));
  render(<TabSyncSettings />);
  await openHistory();
  expect(screen.queryByText('Reading…')).toBeNull();
  await act(async () => { fireEvent.click(screen.getByRole('button', { expanded: false })); });
  await act(async () => { fireEvent.click(await screen.findByRole('button', { name: 'Retry' })); });
  expect(screen.getAllByRole('listitem')).toHaveLength(2);
});

it('lists a long history in steps', async () => {
  history.mockResolvedValue(Array.from({ length: 12 }, (_, at) => layout(at + 1, 2)));
  render(<TabSyncSettings />);
  await openHistory();
  expect(screen.getAllByRole('listitem')).toHaveLength(8);
  fireEvent.click(screen.getByRole('button', { name: 'Show more' }));
  expect(screen.getAllByRole('listitem')).toHaveLength(12);
});

it('offers tabs from before sync only while there are some, and says what was left', async () => {
  const view = render(<TabSyncSettings />);
  expect(screen.queryByRole('button', { name: 'Import' })).toBeNull();
  sync({ legacyCount: 5 });
  importLegacy.mockResolvedValue({ imported: 3, left: 2 });
  view.rerender(<TabSyncSettings />);
  expect(screen.getByText('Earlier tabs in this browser · 5')).toBeInTheDocument();
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Import' })); });
  expect(importLegacy).toHaveBeenCalledTimes(1);
  expect(screen.getByText('Imported: 3. Not confirmed for now and still in this browser: 2.')).toBeInTheDocument();
  // The outcome outlives the row.
  sync({ legacyCount: 0 });
  view.rerender(<TabSyncSettings />);
  expect(screen.queryByRole('button', { name: 'Import' })).toBeNull();
  expect(screen.getByText(/^Imported: 3\./)).toBeInTheDocument();
});

it('says an import did not finish and offers it again', async () => {
  sync({ legacyCount: 1 });
  importLegacy.mockRejectedValue(new Error('timeout'));
  render(<TabSyncSettings />);
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Import' })); });
  expect(screen.getByRole('button', { name: 'Import' })).toBeEnabled();
  expect(screen.getByText(/^The import did not finish\./)).toBeInTheDocument();
});

it('says sync is paused, and what to do, when the account holds too many tabs', async () => {
  sync({ status: 'pending', full: true });
  render(<TabSyncSettings />);
  expect(screen.getAllByRole('status')[0]).toHaveTextContent('Sync paused');
  expect(screen.getByText(/^This account has too many tabs/)).toBeInTheDocument();
});

describe("another browser's tabs", () => {
  const title = "Find another browser's tabs";

  it('are offered only to a browser with its own tabs, and read only when opened', async () => {
    const view = render(<TabSyncSettings />);
    expect(screen.queryByText(title)).toBeNull();
    sync({ mode: 'independent' });
    view.rerender(<TabSyncSettings />);
    expect(otherBackups).not.toHaveBeenCalled();
    await openHistory(title);
    expect(screen.getByRole('listitem')).toHaveTextContent(/^Field work, Index3 tabs/);
  });

  it('are added after the confirmation says nothing is replaced', async () => {
    sync({ mode: 'independent' });
    render(<TabSyncSettings />);
    await openHistory(title);
    const add = () => screen.getByRole('button', { name: 'Add · Field work, Index' });
    await act(async () => { fireEvent.click(add()); });
    let dialog = await screen.findByRole('dialog', { name: 'Add these tabs?' });
    expect(dialog).toHaveTextContent(/3 tabs: Field work, Index\. Only tabs this browser does not have are added/);
    expect(within(dialog).getByRole('button', { name: 'Cancel' })).toHaveFocus();
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' })); });
    expect(importBackup).not.toHaveBeenCalled();

    await act(async () => { fireEvent.click(add()); });
    dialog = await screen.findByRole('dialog', { name: 'Add these tabs?' });
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Add' })); });
    expect(importBackup).toHaveBeenCalledExactlyOnceWith('old-browser');
    expect(restore).not.toHaveBeenCalled();
    expect(await screen.findByText('Tabs added: 2')).toBeInTheDocument();
  });

  it.each([
    ['nothing new', () => importBackup.mockResolvedValue(0), 'No new tabs to add'],
    ['a failure', () => importBackup.mockRejectedValue(new Error('offline')), /^Adding did not finish\./],
  ] as const)('say so for %s', async (_, arrange, text) => {
    arrange();
    sync({ mode: 'independent' });
    render(<TabSyncSettings />);
    await openHistory(title);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /^Add · / })); });
    const dialog = await screen.findByRole('dialog', { name: 'Add these tabs?' });
    await act(async () => { fireEvent.click(within(dialog).getByRole('button', { name: 'Add' })); });
    expect(await screen.findByText(text)).toBeInTheDocument();
  });

  it('withdraw the question when the browser goes back to the shared tabs', async () => {
    sync({ mode: 'independent' });
    const view = render(<TabSyncSettings />);
    await openHistory(title);
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /^Add · / })); });
    await screen.findByRole('dialog', { name: 'Add these tabs?' });
    sync();
    await act(async () => { view.rerender(<TabSyncSettings />); });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(importBackup).not.toHaveBeenCalled();
  });
});

it('is written in Chinese too', async () => {
  setLocale('zh-CN', false);
  render(<TabSyncSettings />);
  expect(screen.getByRole('radio', { name: '所有浏览器' })).toBeChecked();
  expect(screen.getAllByRole('status')[0]).toHaveTextContent('已同步');
  expect(screen.getByText('恢复以前的布局')).toBeInTheDocument();
});
