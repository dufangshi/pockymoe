import { webcrypto } from 'node:crypto';
import { render, screen, waitFor, cleanup } from '@testing-library/react';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import fixture from '../../../../tests/fixtures/public-link-v2.json';
import { PublicThreadPage } from './PublicThreadPage';
import { pinTheme } from '../lib/themePacks';
import { encryptPublicImages, encryptPublicSnapshot } from '../lib/publicLinkCrypto';
import type { PublicTranscriptSnapshot } from '@pockymoe/thread-ui';

vi.mock('@pockymoe/thread-ui', () => ({ PublicTranscript: ({ snapshot, navigation }: { snapshot: PublicTranscriptSnapshot; navigation?: boolean }) => <div data-testid="transcript" data-navigation={navigation} data-image={snapshot.images?.report}>{snapshot.title} {snapshot.theme} {snapshot.stale ? 'stale' : ''}</div> }));
const release = vi.fn();
vi.mock('../lib/themePacks', async (importOriginal) => ({ ...(await importOriginal<object>()), pinTheme: vi.fn(() => release) }));
beforeEach(() => {
  Object.defineProperty(globalThis, 'crypto', { configurable: true, value: webcrypto });
  history.replaceState(null, '', '/');
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
function page(value: unknown, hash = '') {
  history.replaceState(null, '', `/${hash}`);
  const fetch = vi.fn().mockResolvedValue({ ok: true, json: async () => value });
  vi.stubGlobal('fetch', fetch);
  render(<MemoryRouter initialEntries={['/s/test']}><Routes><Route path="/s/:id" element={<PublicThreadPage />} /></Routes></MemoryRouter>);
  return fetch;
}
it('renders version 1 plaintext without a key', async () => {
  page({ ...fixture.snapshot, version: 1, live: false });
  expect(await screen.findByTestId('transcript')).toHaveTextContent(fixture.snapshot.title);
});
it('decrypts version 2 in the browser without sending the fragment to the relay', async () => {
  const fetch = page({ ...fixture.envelope, stale: true }, `#k=${fixture.key}`);
  expect(await screen.findByTestId('transcript')).toHaveTextContent(`${fixture.snapshot.title} light stale`);
  expect(fetch).toHaveBeenCalledWith('/relay/public-links/test', expect.objectContaining({ credentials: 'omit', cache: 'no-store' }));
  expect(fetch.mock.calls[0]![0]).not.toContain('#');
});
it.each([true, false])('keeps the live text visible with a separate image response (available=%s)', async available => {
  const snapshot = await encryptPublicSnapshot({ ...fixture.snapshot, live: true } as PublicTranscriptSnapshot, fixture.key);
  const images = await encryptPublicImages('test', { images: { report: 'data:image/png;base64,AA==' } }, fixture.key);
  const revision = 'a'.repeat(32);
  const fetch = page({ ...snapshot, imageRevision: revision }, `#k=${fixture.key}`);
  fetch.mockResolvedValueOnce({ ok: available, json: async () => images });
  const transcript = await screen.findByTestId('transcript');
  expect(transcript).toHaveTextContent(fixture.snapshot.title);
  expect(fetch).toHaveBeenCalledWith(`/relay/public-links/test/images/${revision}`, expect.objectContaining({ credentials: 'omit', cache: 'no-store' }));
  if (available) await waitFor(() => expect(transcript).toHaveAttribute('data-image', 'data:image/png;base64,AA=='));
  else expect(transcript).not.toHaveAttribute('data-image');
});
it('explains missing and wrong keys and stops retrying until the fragment changes', async () => {
  const fetch = page(fixture.envelope);
  await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('missing its key'));
  expect(screen.queryByTestId('transcript')).toBeNull();
  history.replaceState(null, '', '/#k=AA');
  window.dispatchEvent(new HashChangeEvent('hashchange'));
  await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('link key is wrong'));
  history.replaceState(null, '', `/#k=${fixture.key}`);
  window.dispatchEvent(new HashChangeEvent('hashchange'));
  expect(await screen.findByTestId('transcript')).toHaveTextContent(fixture.snapshot.title);
  expect(fetch).toHaveBeenCalledTimes(3);
});

it('shows every reader the Classic theme in the sharer\'s mode, with turn navigation, and restores the page after', async () => {
  const root = document.documentElement;
  root.setAttribute('data-theme-effective', 'dark');
  root.style.colorScheme = 'dark';
  localStorage.setItem('pockymoe-theme-preset', 'terminal');
  page({ ...fixture.envelope }, `#k=${fixture.key}`);
  const transcript = await screen.findByTestId('transcript');
  expect(pinTheme).toHaveBeenCalledWith('classic');
  expect(transcript).toHaveAttribute('data-navigation', 'true');
  // The fixture was shared in light mode: the page follows it, not the reader.
  expect(root.getAttribute('data-theme-effective')).toBe('light');
  expect(root.style.colorScheme).toBe('light');
  expect(transcript.closest('.public-thread-page')).toHaveAttribute('data-theme-effective', 'light');
  cleanup();
  expect(release).toHaveBeenCalled();
  expect(root.getAttribute('data-theme-effective')).toBe('dark');
  expect(root.style.colorScheme).toBe('dark');
  expect(localStorage.getItem('pockymoe-theme-preset')).toBe('terminal');
});
