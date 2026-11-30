import { act, fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { relayModeActive, request } from '../../../lib/api';
import { markDeviceResourceCacheStale } from '../../../lib/useDeviceResource';
import { SourceControlSettings } from './SourceControlSettings';

vi.mock('../../../lib/api', () => ({
  request: vi.fn(),
  relayModeActive: vi.fn(() => false),
}));

beforeEach(() => {
  setLocale('en', false);
  vi.mocked(relayModeActive).mockReturnValue(false);
  vi.mocked(request).mockReset();
});

it('shows a skeleton on first load, renders cached settings on remount and keeps unsaved instructions on background refresh', async () => {
  let resolveRefresh!: (value: unknown) => void;
  let calls = 0;
  vi.mocked(request).mockImplementation(() => {
    calls += 1;
    if (calls === 1) {
      return Promise.resolve({
        hosts: [{ host: 'github.com', kind: 'github', enabled: true, hasToken: true }],
        writingInstructions: 'Keep PRs concise.',
      });
    }
    return new Promise(resolve => { resolveRefresh = resolve; });
  });

  const first = render(<MemoryRouter><SourceControlSettings deviceId={null} /></MemoryRouter>);
  expect(screen.getByTestId('settings-skeleton')).toBeVisible();
  expect(await screen.findByDisplayValue('Keep PRs concise.')).toBeVisible();
  first.unmount();

  markDeviceResourceCacheStale();
  render(<MemoryRouter><SourceControlSettings deviceId={null} /></MemoryRouter>);
  expect(screen.queryByTestId('settings-skeleton')).toBeNull();
  const textarea = screen.getByDisplayValue('Keep PRs concise.');
  fireEvent.change(textarea, { target: { value: 'My unsaved draft.' } });

  await act(async () => {
    resolveRefresh({
      hosts: [{ host: 'github.com', kind: 'github', enabled: true, hasToken: true }],
      writingInstructions: 'Server updated text.',
    });
  });
  expect(screen.getByDisplayValue('My unsaved draft.')).toBeVisible();
});
