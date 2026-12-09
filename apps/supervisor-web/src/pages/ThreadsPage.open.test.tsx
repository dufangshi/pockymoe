import { cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import type { RuntimeConfigDto } from '@pockymoe/shared';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { fetchRuntimeConfig, fetchThreads, fetchWorkspaces, markWorkspaceOpened } from '../lib/api';
import { HostCapabilitiesProvider } from '../lib/hostCapabilities';
import { ThreadsPage } from './ThreadsPage';

vi.mock('../lib/api', async original => ({ ...(await original<typeof import('../lib/api')>()), fetchRuntimeConfig: vi.fn(), fetchThreads: vi.fn(), fetchWorkspaces: vi.fn(), markWorkspaceOpened: vi.fn() }));
vi.mock('../components/DeviceMonitor', () => ({ DeviceMonitor: () => null }));
vi.mock('../components/onboarding/TourProvider', () => ({ TourLauncherButton: () => null }));

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn();
  setLocale('en', false);
  vi.mocked(fetchRuntimeConfig).mockResolvedValue({} as RuntimeConfigDto);
  vi.mocked(markWorkspaceOpened).mockResolvedValue({} as never);
});
afterEach(() => { cleanup(); vi.clearAllMocks(); });

// docs/workspaces.md: opening a workspace's thread list records it as opened.
it("records the owner opening a workspace's thread list", async () => {
  vi.mocked(fetchThreads).mockResolvedValue([]);
  vi.mocked(fetchWorkspaces).mockResolvedValue([{ id: 'project', label: 'Project', absPath: '/project' }] as never);
  render(<MemoryRouter initialEntries={['/threads?workspaceId=project']}><HostCapabilitiesProvider scope="local"><Routes>
    <Route path="/threads" element={<ThreadsPage />} />
  </Routes></HostCapabilitiesProvider></MemoryRouter>);
  expect(await screen.findByRole('heading', { name: /^Project$/ })).toBeVisible();
  await waitFor(() => expect(markWorkspaceOpened).toHaveBeenCalledExactlyOnceWith('project'));
});
