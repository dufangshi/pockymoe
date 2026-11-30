import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { relayModeActive, request } from '../../../lib/api';
import { clearDeviceResourceCache, markDeviceResourceCacheStale } from '../../../lib/useDeviceResource';
import { SourceControlSettings } from './SourceControlSettings';

vi.mock('../../../lib/api', () => ({
  request: vi.fn(),
  relayModeActive: vi.fn(() => false),
}));

beforeEach(() => {
  clearDeviceResourceCache();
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

it('explains API vs Git credentials, shows host sign-in state and consequences, token links/scopes, saved badge and char counts', async () => {
  vi.mocked(request).mockImplementation((input) => {
    const path = String(input);
    if (path.endsWith('/workspaces')) return Promise.resolve([]);
    return Promise.resolve({
      hosts: [
        { host: 'github.com', kind: 'github', enabled: true, hasToken: true, authenticated: true },
        { host: 'gitlab.com', kind: 'gitlab', enabled: true, hasToken: false, authenticated: false },
        { host: 'codeberg.org', kind: 'forgejo', enabled: false, hasToken: false },
      ],
      writingInstructions: 'Keep PRs short.',
      generation: { source: 'auto' },
      review: {
        removeAgentCredits: true,
        guideInstructions: 'Highlight breaking changes.',
        guideWorkspaceInstructions: {},
        guideSource: 'auto',
        guideModel: '',
      },
    });
  });

  render(<MemoryRouter><SourceControlSettings deviceId={null} /></MemoryRouter>);

  expect(await screen.findByText(/pockymoe pr \/ pockymoe issue/i)).toBeVisible();
  expect(screen.getByText(/Git push and pull still use Git’s own credentials/i)).toBeVisible();

  // Host statuses and consequences when not signed in
  expect(screen.getByText('Saved token')).toBeVisible();
  expect(screen.getAllByText('Not signed in')).toHaveLength(2);
  expect(screen.getByText(/glab auth login/i)).toBeVisible();
  expect(screen.getByText(/Forgejo \/ Gitea requires a saved token/i)).toBeVisible();

  // Saved secret badge appears for github.com (hasToken: true) and disappears when selecting gitlab.com
  expect(screen.getByText('Saved')).toBeVisible();
  const ghLink = screen.getByRole('link', { name: /Create fine-grained token on github\.com/i });
  expect(ghLink).toHaveAttribute('href', 'https://github.com/settings/personal-access-tokens/new');
  expect(screen.getByText(/Pull requests \(Read & write\)/i)).toBeVisible();

  fireEvent.click(screen.getByRole('button', { name: /gitlab\.com/i }));
  expect(screen.queryByText('Saved')).toBeNull();
  const glLink = screen.getByRole('link', { name: /Create personal access token on gitlab\.com/i });
  expect(glLink).toHaveAttribute('href', 'https://gitlab.com/-/user_settings/personal_access_tokens');
  expect(screen.getByText(/Required scope: api/i)).toBeVisible();

  fireEvent.click(screen.getByRole('button', { name: /codeberg\.org/i }));
  const fgLink = screen.getByRole('link', { name: /Create application token on codeberg\.org/i });
  expect(fgLink).toHaveAttribute('href', 'https://codeberg.org/user/settings/applications');
  expect(screen.getByText(/write:repository, write:issue, read:user/i)).toBeVisible();

  // Live character counts
  expect(screen.getByText('15 / 16,000')).toBeVisible();
  expect(screen.getByText('27 / 4,000')).toBeVisible();

  // Immediate switches use data-switch
  const reviewSection = screen.getByRole('region', { name: 'Pull request review' });
  const removeCredits = within(reviewSection).getByRole('checkbox', { name: /Remove agent credits when merging by default/i });
  expect(removeCredits).toBeChecked();
  expect(removeCredits).toHaveAttribute('data-switch');
});

it('renders Chinese explanations when locale is zh-CN', async () => {
  setLocale('zh-CN', false);
  vi.mocked(request).mockImplementation((input) => {
    const path = String(input);
    if (path.endsWith('/workspaces')) return Promise.resolve([]);
    return Promise.resolve({
      hosts: [{ host: 'github.com', kind: 'github', enabled: true, hasToken: false, authenticated: true }],
      writingInstructions: '',
      generation: { source: 'auto' },
    });
  });

  render(<MemoryRouter><SourceControlSettings deviceId={null} /></MemoryRouter>);

  expect(await screen.findByText(/Git 面板中的 PR 浏览与创建/)).toBeVisible();
  expect(screen.getByText(/Git 的 push \/ pull 仍使用你本机 Git 自身的凭据/)).toBeVisible();
  expect(screen.getByText('gh 登录')).toBeVisible();
  expect(screen.getByRole('link', { name: /在 github\.com 创建细粒度令牌/ })).toBeVisible();
});
