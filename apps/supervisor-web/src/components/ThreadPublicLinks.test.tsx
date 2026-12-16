import { webcrypto } from 'node:crypto';
import { StrictMode } from 'react';
import { render, screen, waitFor, cleanup, fireEvent } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { ThreadPublicLinks } from './ThreadPublicLinks';
import { request, fetchThreadDetail, fetchThreadExportTurns } from '../lib/api';
import { createPublicLinkKey, decryptPublicImages, decryptPublicSnapshot, encryptPublicSnapshot, rememberPublicLinkKey } from '../lib/publicLinkCrypto';
import { copyWorkspaceImages, loadExportSnapshotReport } from '../lib/transcriptExport';

vi.mock('../lib/api', () => ({ request: vi.fn(), fetchThreadDetail: vi.fn(), fetchThreadExportTurns: vi.fn() }));
vi.mock('../lib/transcriptExport', () => ({ loadExportSnapshotReport: vi.fn(), copyWorkspaceImages: vi.fn() }));
afterEach(() => { cleanup(); vi.restoreAllMocks(); });
beforeEach(() => { localStorage.clear(); Object.defineProperty(globalThis, 'crypto', { configurable: true, value: webcrypto }); vi.clearAllMocks(); vi.mocked(fetchThreadExportTurns).mockResolvedValue({ totalTurnCount: 2, turns: [1, 2].map(n => ({ turnId: `turn-${n}`, turnNumber: n, status: 'completed', startedAt: null, userPromptPreview: `Prompt ${n}` })) }); });

it('waits for explicit creation and shares only selected turns', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
  vi.mocked(loadExportSnapshotReport).mockResolvedValue({ snapshot: { title: 'Test snapshot', turns: [] }, omittedImages: 0 } as never);
  let resolveList!: (value: unknown) => void;
  vi.mocked(request).mockImplementation(async (_url, init) => {
    if (init?.method === 'POST') return { id: 'new-link', turnCount: 1, createdAt: '2026-09-19T12:00:00Z' };
    return new Promise((resolve) => { resolveList = resolve; });
  });
  render(<StrictMode><ThreadPublicLinks deviceId="mac" threadId="thread" /></StrictMode>);
  await waitFor(() => expect(screen.getByRole('button', { name: 'Create & copy link' })).toBeEnabled());
  expect(loadExportSnapshotReport).not.toHaveBeenCalled();
  fireEvent.click(screen.getByLabelText('Choose turns'));
  fireEvent.click(screen.getByLabelText('Share turn 1'));
  fireEvent.click(screen.getByRole('button', { name: 'Create & copy link' }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringMatching(/\/s\/new-link#k=[\w-]{43}$/)));
  resolveList([]);
  await waitFor(() => expect(screen.getByLabelText('Public share URL')).toHaveValue(writeText.mock.calls[0]![0]));
  expect(vi.mocked(request).mock.calls.filter(([, init]) => init?.method === 'POST')).toHaveLength(1);
  // Links publish the agent's prose (docs/account-key-trust.md#public-links).
  expect(loadExportSnapshotReport).toHaveBeenCalledWith('thread', { mode: 'selected', turnIds: ['turn-2'] }, false, { prose: true });
  expect(screen.getByRole('status')).toHaveTextContent('Read-only link copied');
  const body = JSON.parse(vi.mocked(request).mock.calls.find(([, init]) => init?.method === 'POST')![1]!.body as string);
  expect(Object.keys(body.snapshot)).toEqual(['version', 'iv', 'ciphertext']);
  expect(body.encryptionKey).toBeUndefined();
  expect(await decryptPublicSnapshot(body.snapshot, new URL(writeText.mock.calls[0]![0]).hash)).toMatchObject({ turns: [] });
});

it('retains the created URL when clipboard access is unavailable', async () => {
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: undefined });
  vi.mocked(loadExportSnapshotReport).mockResolvedValue({ snapshot: { title: 'Test snapshot', turns: [] }, omittedImages: 0 } as never);
  vi.mocked(request).mockImplementation(async (_url, init) => init?.method === 'POST'
    ? { id: 'manual-copy', turnCount: 1, createdAt: '2026-09-19T12:00:00Z' } : []);
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  await waitFor(() => expect(screen.getByRole('button', { name: 'Create & copy link' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Create & copy link' }));
  await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('Link created'));
  expect((screen.getByLabelText('Public share URL') as HTMLInputElement).value).toMatch(/\/s\/manual-copy#k=[\w-]{43}$/);
});

it('requires explicit live consent and configures the device before publishing its capability', async () => {
  vi.mocked(request).mockImplementation(async (url, init) => {
    if (String(url).endsWith('/publications')) return { token: 'capability', snapshot: { version: 2, iv: 'opaque', ciphertext: 'opaque' } };
    if (init?.method === 'POST') return { id: 'live-link', live: true, turnCount: 2, createdAt: '2026-09-19T12:00:00Z' };
    return [];
  });
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  const consent = screen.getByRole('checkbox', { name: /Keep updated/ });
  expect(consent).not.toBeChecked();
  fireEvent.click(consent);
  await waitFor(() => expect(screen.getByRole('button', { name: 'Create & copy link' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Create & copy link' }));
  await screen.findByLabelText('Public share URL');
  const posts = vi.mocked(request).mock.calls.filter(([, init]) => init?.method === 'POST');
  expect(posts[0]?.[0]).toBe('api/threads/thread/publications');
  expect(JSON.parse(posts[0]![1]!.body as string).turnIds).toEqual(['turn-1', 'turn-2']);
  expect(JSON.parse(posts[0]![1]!.body as string).encryptionKey).toMatch(/^[\w-]{43}$/);
  expect(JSON.parse(posts[1]![1]!.body as string).encryptionKey).toBeUndefined();
  expect(JSON.parse(posts[1]![1]!.body as string).snapshot).toBeUndefined();
  expect(JSON.parse(posts[1]![1]!.body as string).publicationToken).toBe('capability');
  expect(loadExportSnapshotReport).not.toHaveBeenCalled();
});

it('asks before copying visible reply images to the original live link and binds the encrypted copies to it', async () => {
  const key = createPublicLinkKey();
  rememberPublicLinkKey('photo-link', key);
  const envelope = await encryptPublicSnapshot({ title: 'Photo', live: true, turns: [{ messages: [
    { role: 'assistant', text: '![fig](file:///work/report.png) [view](report.png) ![ignored](/outside/path.png)' },
    { role: 'user', text: '![ignored](private.png)' },
  ] }] } as never, key);
  vi.mocked(fetchThreadDetail).mockResolvedValue({ workspace: { id: 'workspace', absPath: '/work' } } as never);
  vi.mocked(request).mockImplementation(async url => String(url).startsWith('relay/thread-links')
    ? [{ id: 'photo-link', version: 2, live: true, createdAt: '2026-09-19T12:00:00Z' }] : envelope);
  const payload = { images: { 'report.png': 'data:image/png;base64,AA==' } };
  vi.mocked(copyWorkspaceImages).mockResolvedValue({ payload, omittedImages: 0 });
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'Sync images' }));
  const confirm = await screen.findByRole('button', { name: 'Share images' });
  expect(screen.getByRole('dialog')).toHaveTextContent('report.png');
  expect(screen.getByRole('dialog')).not.toHaveTextContent(/private.png|outside/);
  expect(copyWorkspaceImages).not.toHaveBeenCalled();
  fireEvent.click(confirm);
  await screen.findByText(/1 image is now available/);
  const put = vi.mocked(request).mock.calls.find(([,init]) => init?.method === 'PUT')!;
  expect(put[0]).toBe('relay/public-links/photo-link/images');
  const stored = JSON.parse(put[1]!.body as string);
  expect(Object.keys(stored)).toEqual(['version', 'iv', 'ciphertext']);
  expect(await decryptPublicImages('photo-link', stored, `#k=${key}`)).toMatchObject(payload);
  await expect(decryptPublicImages('different', stored, `#k=${key}`)).rejects.toThrow();
  await expect(decryptPublicSnapshot(stored, `#k=${key}`)).rejects.toThrow();
});

it('withholds encrypted URLs whose keys were not kept and preserves legacy copy URLs', async () => {
  vi.mocked(request).mockResolvedValue([
    { id: 'missing-key', version: 2, createdAt: '2026-09-19T12:00:00Z' },
    { id: 'legacy', version: 1, turnCount: 2, createdAt: '2026-09-19T12:00:00Z' },
  ]);
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  const urls = await screen.findAllByLabelText('Public share URL');
  expect(urls[0]).toHaveValue('Link key is unavailable in this browser.');
  expect(urls[1]).toHaveValue(`${location.origin}/s/legacy`);
  expect(screen.getAllByRole('button', { name: 'Copy share link' })[0]).toBeDisabled();
});

it('rejects older live publishers before forwarding any plaintext to the relay', async () => {
  vi.mocked(request).mockImplementation(async (url, init) => {
    if (String(url).endsWith('/publications')) return { token: 'old-capability', snapshot: { title: 'private', live: true, turns: [] } };
    if (init?.method === 'DELETE') return undefined;
    return [];
  });
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  fireEvent.click(screen.getByRole('checkbox', { name: /Keep updated/ }));
  await waitFor(() => expect(screen.getByRole('button', { name: 'Create & copy link' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Create & copy link' }));
  await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('Update the device'));
  expect(vi.mocked(request).mock.calls.some(([url, init]) => url === 'relay/thread-links' && init?.method === 'POST')).toBe(false);
  expect(request).toHaveBeenCalledWith('api/publications/old-capability', { method: 'DELETE' });
});

it('revokes a persisted live publication through the owner channel as well as the relay', async () => {
  vi.mocked(request).mockImplementation(async (_url, init) => init?.method === 'DELETE' ? undefined : [
    { id: 'revoke-live', version: 2, live: true, publicationToken: 'publication-capability', createdAt: '2026-09-19T12:00:00Z' },
  ]);
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'Revoke share link' }));
  await waitFor(() => expect(request).toHaveBeenCalledWith('api/publications/publication-capability', { method: 'DELETE' }));
  expect(request).toHaveBeenCalledWith('relay/public-links/revoke-live', { method: 'DELETE' });
  expect(screen.queryByLabelText('Public share URL')).toBeNull();
});

it('creates the link without unreadable images and says how many were left out', async () => {
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: vi.fn().mockResolvedValue(undefined) } });
  vi.mocked(loadExportSnapshotReport).mockResolvedValue({ snapshot: { title: 'Fork', turns: [] }, omittedImages: 2 } as never);
  vi.mocked(request).mockImplementation(async (_url, init) => init?.method === 'POST'
    ? { id: 'partial', turnCount: 2, createdAt: '2026-12-10T12:00:00Z' } : []);
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  await waitFor(() => expect(screen.getByRole('button', { name: 'Create & copy link' })).toBeEnabled());
  expect(screen.queryByText(/images were left out/)).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Create & copy link' }));
  expect(await screen.findByText('2 images were left out. Their descriptions or file names are still shown.')).toHaveAttribute('role', 'status');
  expect((screen.getByLabelText('Public share URL') as HTMLInputElement).value).toMatch(/\/s\/partial#k=/);
  expect(screen.queryByRole('alert')).toBeNull();
});

it('warns about images a live publication left out', async () => {
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: vi.fn().mockResolvedValue(undefined) } });
  vi.mocked(request).mockImplementation(async (url, init) => {
    if (String(url).endsWith('/publications')) return { token: 'capability', snapshot: { version: 2, iv: 'opaque', ciphertext: 'opaque' }, omittedImages: 1 };
    if (init?.method === 'POST') return { id: 'live-partial', live: true, turnCount: 2, createdAt: '2026-12-10T12:00:00Z' };
    return [];
  });
  render(<ThreadPublicLinks deviceId="mac" threadId="thread" />);
  fireEvent.click(screen.getByRole('checkbox', { name: /Keep updated/ }));
  await waitFor(() => expect(screen.getByRole('button', { name: 'Create & copy link' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Create & copy link' }));
  expect(await screen.findByText('1 image was left out. Its description or file name is still shown.')).toBeInTheDocument();
});
