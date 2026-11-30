import { fireEvent, render as baseRender, screen, waitFor, within } from '@testing-library/react';
import type { ReactElement } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { PullRequestsPanel } from './PullRequestsPanel';

const render = (ui: ReactElement) => baseRender(ui, { wrapper: MemoryRouter });

const request = vi.hoisted(() => vi.fn());
const action = vi.hoisted(() => vi.fn());
const confirmAsync = vi.hoisted(() => vi.fn(() => Promise.resolve(true)));

vi.mock('../../../lib/api', () => ({ request }));
vi.mock('./api', () => ({ sourceRoot: () => 'api', sourceAction: action }));
vi.mock('@pockymoe/thread-ui', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@pockymoe/thread-ui')>();
  return {
    ...actual,
    confirmAsync,
  };
});

beforeEach(() => {
  localStorage.clear();
  setLocale('en');
  request.mockReset();
  action.mockReset();
  confirmAsync.mockClear();
  request.mockImplementation(async (path: string) => {
    if (path.includes('/source-control/pull-requests')) {
      return {
        state: 'open',
        pulls: [
          {
            url: 'https://github.com/a/b/pull/42',
            number: 42,
            title: 'Review me',
            state: 'open',
            draft: false,
            author: { login: 'alice' },
            repository: { owner: 'a', name: 'b', host: 'github.com', kind: 'github' },
            headRef: 'feat/x',
            baseRef: 'main',
            headSha: 'reviewed-head',
            createdAt: '2026-11-29T10:00:00Z',
            updatedAt: '2026-11-29T11:00:00Z',
            checks: 'passed',
            reviewDecision: null,
            requestedReviewers: [],
            additions: 10,
            deletions: 2,
            changedFiles: 1,
            comments: 0,
            labels: [],
          },
        ],
        fetchedAt: '2026-11-29T11:00:00Z',
        viewers: {},
        repositories: [{ repository: { owner: 'a', name: 'b', host: 'github.com', kind: 'github' }, workspaceId: 'w1', workspaceLabel: 'b' }],
      };
    }
    if (path.includes('/pull-request-views')) {
      return { views: [] };
    }
    return {
      links: [
        {
          url: 'https://github.com/a/b/pull/42',
          number: 42,
          kind: 'pr',
          repository: { owner: 'a', name: 'b', host: 'github.com', kind: 'github' },
        },
      ],
    };
  });
  action.mockImplementation(async (_thread: string, op: string) => {
    if (op === 'show') {
      return { data: { title: 'Review me', body: '**Summary** details', head: { sha: 'reviewed-head' }, state: 'open' } };
    }
    if (op === 'watchStatus') return { state: { active: false } };
    if (op === 'checks') return { data: { check_runs: [{ name: 'cargo test', conclusion: 'success' }] } };
    if (op === 'list') {
      return {
        data: [
          { number: 99, title: 'Merged cleanup', state: 'closed', merged_at: '2026-11-29T00:00:00Z', html_url: 'https://github.com/a/b/pull/99', user: { login: 'bob' } },
        ],
      };
    }
    return { data: [] };
  });
});

it('merges only the displayed head via split button and supports choosing merge method', async () => {
  render(<PullRequestsPanel threadId="thread" workingCopyId="copy" deviceId="device" />);
  fireEvent.click(await screen.findByRole('button', { name: 'a/b · PR #42' }));
  await screen.findByRole('heading', { name: /#42 Review me/ });

  // Switch merge method via the split button's menu
  fireEvent.click(screen.getByRole('button', { name: 'Merge method' }));
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Rebase' }));

  fireEvent.click(screen.getByRole('button', { name: /Merge.*Rebase/ }));
  await waitFor(() =>
    expect(action).toHaveBeenCalledWith(
      'thread',
      'merge',
      expect.objectContaining({
        number: 42,
        method: 'rebase',
        expectedHead: 'reviewed-head',
        workingCopyId: 'copy',
        url: 'https://github.com/a/b/pull/42',
      }),
      'device',
    ),
  );
});

it('collapses body to a rendered preview with Edit toggle and exposes tabs + secondary menu', async () => {
  render(<PullRequestsPanel threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'a/b · PR #42' }));
  await screen.findByRole('heading', { name: /#42 Review me/ });

  // Rendered preview is shown by default without the title/body form inputs
  expect(screen.getByText('Summary')).toBeVisible();
  expect(screen.queryByLabelText('Title')).toBeNull();

  // Clicking Edit opens title/body inputs and Update saves & returns to preview
  fireEvent.click(screen.getByRole('button', { name: 'Edit' }));
  expect(screen.getByLabelText('Title')).toHaveValue('Review me');
  fireEvent.change(screen.getByLabelText('Body'), { target: { value: 'Updated notes' } });
  fireEvent.click(screen.getByRole('button', { name: 'Update' }));
  await waitFor(() =>
    expect(action).toHaveBeenCalledWith('thread', 'update', expect.objectContaining({ title: 'Review me', body: 'Updated notes' }), undefined),
  );
  expect(await screen.findByText('Updated notes')).toBeVisible();
  expect(screen.queryByLabelText('Title')).toBeNull();

  // Detail sections are accessible tabs
  fireEvent.click(screen.getByRole('tab', { name: 'Checks' }));
  expect(await screen.findByText('cargo test')).toBeVisible();

  // Secondary actions live in the ⋯ menu
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
  const menu = await screen.findByRole('menu', { name: 'More actions' });
  expect(within(menu).getByRole('menuitem', { name: 'Ready for review' })).toBeVisible();
  expect(within(menu).getByRole('menuitem', { name: 'Watch' })).toBeVisible();
  expect(within(menu).getByRole('menuitem', { name: 'Create worktree' })).toBeVisible();
  expect(within(menu).getByRole('menuitem', { name: 'Open in browser' })).toHaveAttribute('href', 'https://github.com/a/b/pull/42');
});

it('preserves comment drafts after a failed host request', async () => {
  render(<PullRequestsPanel threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'a/b · PR #42' }));
  await screen.findByRole('heading', { name: /#42 Review me/ });
  action.mockRejectedValueOnce(new Error('Host unavailable'));
  fireEvent.change(screen.getByLabelText('Comment'), { target: { value: 'Keep this draft' } });
  fireEvent.click(screen.getByRole('button', { name: /^Comment$/ }));
  await screen.findByRole('button', { name: 'Why it failed' });
  expect(screen.getByDisplayValue('Keep this draft')).toBeTruthy();
});

it('shows setup failure and output while retaining the created worktree result', async () => {
  render(<PullRequestsPanel threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'a/b · PR #42' }));
  await screen.findByRole('heading', { name: /#42 Review me/ });
  action.mockResolvedValueOnce({
    workingCopy: { path: '/tmp/new-copy' },
    setup: { completed: false, error: 'Setup command 1 failed', output: ['Installing dependencies', 'Missing local fixture'] },
  });
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Create worktree' }));
  await screen.findByText('Worktree created; setup failed');
  expect(screen.getByText(/Installing dependencies/)).toBeTruthy();
  expect(screen.getByText(/Missing local fixture/)).toBeTruthy();
});

it('shows merged state when the host closes a successfully merged PR and disables merge controls', async () => {
  action.mockImplementation(async (_thread: string, op: string) =>
    op === 'show'
      ? { data: { title: 'Already merged', head: { sha: 'merged-head' }, state: 'closed', merged: true } }
      : op === 'watchStatus'
        ? { state: { active: false } }
        : { data: [] },
  );
  render(<PullRequestsPanel threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'a/b · PR #42' }));
  await screen.findByText('State: Merged');
  expect(screen.getByRole('button', { name: /Merge ·/ })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Merge method' })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Auto-merge' })).toBeDisabled();
});

it('remembers the state filter per browser, sends state to host list, and keeps All pull requests in the dock', async () => {
  render(<PullRequestsPanel threadId="thread" />);
  await screen.findByRole('button', { name: 'a/b · PR #42' });

  // Explicit Open in new page link points to /pull-requests, while All pull requests stays in dock
  expect(screen.getByRole('link', { name: 'Open in new page' })).toHaveAttribute('href', '/pull-requests');

  // Switch state filter to Merged, browse, and verify count + state summary + localStorage persistence
  fireEvent.click(screen.getByRole('combobox', { name: 'State filter' }));
  fireEvent.click(await screen.findByRole('option', { name: 'Merged' }));
  expect(localStorage.getItem('pockymoe.pr.listState')).toBe('merged');

  fireEvent.click(screen.getByRole('button', { name: 'Browse' }));
  await waitFor(() =>
    expect(action).toHaveBeenCalledWith('thread', 'list', expect.objectContaining({ kind: 'pr', state: 'merged' }), undefined),
  );
  expect(await screen.findByText('Merged · 1 pull request')).toBeVisible();
  expect(screen.getByText('#99 Merged cleanup')).toBeVisible();

  // Clicking All pull requests opens the list inside the dock with an explicit Open in new page link
  fireEvent.click(screen.getByRole('button', { name: 'All pull requests' }));
  const dockAll = await screen.findByTestId('pr-dock-all');
  expect(within(dockAll).getByRole('link', { name: 'Open in new page' })).toHaveAttribute('href', '/pull-requests');
  expect(await within(dockAll).findByText('Open · 1 pull request')).toBeVisible();
  expect(within(dockAll).getByText('Review me')).toBeVisible();
});
