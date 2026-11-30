import { fireEvent, render as baseRender, screen, waitFor, within } from '@testing-library/react';
import type { ReactElement } from 'react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { detail as reviewDetailFixture } from './review/fixtures.test-data';
import { PullRequestsPanel } from './PullRequestsPanel';

const render = (ui: ReactElement) => baseRender(ui, { wrapper: MemoryRouter });

const request = vi.hoisted(() => vi.fn());
const deviceRequest = vi.hoisted(() => vi.fn());
const action = vi.hoisted(() => vi.fn());
const confirmAsync = vi.hoisted(() => vi.fn(() => Promise.resolve(true)));

vi.mock('../../../lib/api', () => ({ request, deviceRequest }));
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
  deviceRequest.mockReset();
  action.mockReset();
  confirmAsync.mockClear();

  deviceRequest.mockImplementation(async (_device: unknown, path: string) => {
    if (path.includes('/git/branches')) {
      return {
        current: 'feat/auth',
        detached: false,
        branches: [
          { name: 'feat/auth', upstream: 'origin/feat/auth', ahead: 1, behind: 0, remote: false },
          { name: 'main', upstream: 'origin/main', ahead: 0, behind: 0, remote: false },
          { name: 'origin/main', ahead: 0, behind: 0, remote: true },
        ],
      };
    }
    return {};
  });

  request.mockImplementation(async (path: string, init?: RequestInit) => {
    if (path.includes('/source-control/pull-requests/detail')) {
      const parsed = JSON.parse(String(init?.body ?? '{}')) as { url?: string };
      const isMerged = parsed.url?.endsWith('/39');
      return reviewDetailFixture({
        url: parsed.url ?? 'https://github.com/a/b/pull/42',
        number: isMerged ? 39 : 42,
        title: isMerged ? 'Already merged' : 'Review me',
        state: isMerged ? 'merged' : 'open',
        mergeState: isMerged ? 'conflicts' : 'clean',
        mergeable: !isMerged,
        headSha: isMerged ? 'merged-head' : 'reviewed-head',
      });
    }
    if (path.includes('/source-control/pull-requests/update') || path.includes('/source-control/pull-requests/')) {
      return { ok: true };
    }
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
    if (op === 'watchStatus') return { state: { active: false } };
    if (op === 'cleanup') return { suggestions: [] };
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

it('opens PullRequestReview directly from a linked PR row (single detail view) and reports phone detail state', async () => {
  const onDetailOpenChange = vi.fn();
  render(
    <PullRequestsPanel
      threadId="thread"
      workingCopyId="copy"
      deviceId="device"
      repoLabel="a/b · feat/auth"
      onDetailOpenChange={onDetailOpenChange}
    />,
  );

  // Enriched linked PR row shows title, Open badge, check mark — and no duplicate Review icon button.
  // The title arrives with the row's second (enrichment) request; allow for a loaded CI runner.
  const rowBtn = await screen.findByRole('button', { name: /#42.*Review me/ }, { timeout: 5000 });
  expect(within(rowBtn).getByText('Open')).toBeVisible();
  expect(screen.queryByRole('button', { name: 'Review #42' })).toBeNull();
  expect(screen.queryByTestId('pr-detail-card')).toBeNull();

  // Clicking the row enters the unified PullRequestReview directly.
  fireEvent.click(rowBtn);
  const review = await screen.findByTestId('pr-review');
  expect(within(review).getByRole('heading', { name: /Review me/ })).toBeVisible();
  expect(screen.queryByTestId('pr-detail-card')).toBeNull();
  expect(onDetailOpenChange).toHaveBeenCalledWith(true);

  // Phone back bar shows repo context and returns to the PR list cleanly.
  const phoneBar = screen.getByTestId('pr-phone-bar');
  expect(within(phoneBar).getByText('a/b · feat/auth')).toBeVisible();
  fireEvent.click(within(phoneBar).getByRole('button', { name: 'Back to PRs' }));
  await screen.findByRole('button', { name: /#42.*Review me/ });
  expect(onDetailOpenChange).toHaveBeenLastCalledWith(false);
});

it('shows merged PR state in the unified review view without conflict claim or merge/review controls', async () => {
  request.mockImplementation(async (path: string) => {
    if (path.includes('/source-control/pull-requests/detail')) {
      return reviewDetailFixture({
        url: 'https://github.com/a/b/pull/39',
        number: 39,
        title: 'Already merged',
        state: 'merged',
        mergeState: 'conflicts',
        mergeable: false,
        headSha: 'merged-head',
      });
    }
    if (path.includes('/source-control/pull-requests')) {
      return { state: 'all', pulls: [], fetchedAt: '2026-11-29T11:00:00Z', viewers: {}, repositories: [] };
    }
    return {
      links: [
        { url: 'https://github.com/a/b/pull/39', number: 39, kind: 'pr', repository: { owner: 'a', name: 'b', host: 'github.com', kind: 'github' } },
      ],
    };
  });

  render(<PullRequestsPanel threadId="thread" workingCopyId="copy" />);
  fireEvent.click(await screen.findByRole('button', { name: /a\/b · PR #39/ }));
  const review = await screen.findByTestId('pr-review');
  expect(within(review).getByText('Merged')).toBeVisible();
  expect(within(review).queryByText(/Conflicts/)).toBeNull();
  expect(within(review).queryByRole('button', { name: /^Merge$/ })).toBeNull();
  expect(within(review).queryByRole('button', { name: /^Review/ })).toBeNull();
  expect(within(review).queryByRole('button', { name: 'Request review' })).toBeNull();
});

it('shows Create worktree setup failure and output inside the unified review view', async () => {
  render(<PullRequestsPanel threadId="thread" workingCopyId="copy" />);
  fireEvent.click(await screen.findByRole('button', { name: /#42.*Review me/ }));
  await screen.findByRole('heading', { name: /Review me/ });
  action.mockResolvedValueOnce({
    workingCopy: { path: '/tmp/new-copy' },
    setup: { completed: false, error: 'Setup command 1 failed', output: ['Installing dependencies', 'Missing local fixture'] },
  });
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Create working directory' }));
  await screen.findByText('Working directory created; setup failed');
  expect(screen.getByText(/Installing dependencies/)).toBeTruthy();
  expect(screen.getByText(/Missing local fixture/)).toBeTruthy();
});

it('pre-fills New pull request with current branch and default branch, folds Stack on PR, and gates Publish repository on missing remote', async () => {
  request.mockImplementation(async (path: string) => {
    if (path.includes('/pull-requests')) return { links: [] };
    return {};
  });

  // Repository WITH a remote (hasRemote=true / origin/main branch): must NOT offer "Publish repository".
  const { unmount } = render(
    <PullRequestsPanel
      threadId="thread"
      workingCopyId="copy"
      currentBranch="feat/auth"
      defaultBranch="main"
      hasRemote
    />,
  );
  await screen.findByText('No linked PRs or issues');
  expect(screen.queryByText('Publish repository')).toBeNull();
  // Cleanup suggestions stays hidden when there are 0 suggestions.
  expect(screen.queryByRole('button', { name: /Cleanup suggestions/ })).toBeNull();

  // Open New PR: Head branch pre-filled with feat/auth, Base branch pre-filled with main, Stack folded.
  fireEvent.click(screen.getByRole('button', { name: 'New PR' }));
  const form = await screen.findByTestId('pr-create-form');
  expect(within(form).getByLabelText('Head branch')).toHaveValue('feat/auth');
  expect(within(form).getByRole('combobox', { name: 'Base branch' })).toHaveTextContent('main');
  const advanced = form.querySelector('details.pr-advanced')!;
  expect(advanced).not.toHaveAttribute('open');
  expect(within(form).getByText('Advanced options')).toBeVisible();
  unmount();

  // Repository confirmed WITHOUT any remote: offers "Publish repository" and shows Cleanup suggestions count when present.
  deviceRequest.mockResolvedValueOnce({ current: 'main', detached: false, branches: [{ name: 'main', ahead: 0, behind: 0, remote: false }] });
  action.mockImplementation(async (_thread: string, op: string) => {
    if (op === 'cleanup') return { suggestions: [{ workingCopyId: 'wc-old', path: '/tmp/wt-old' }] };
    return { data: [] };
  });
  render(<PullRequestsPanel threadId="thread" workingCopyId="copy" currentBranch="main" hasRemote={false} />);
  expect(await screen.findByText('Publish repository', { selector: 'summary' })).toBeVisible();
  expect(await screen.findByRole('button', { name: 'Cleanup suggestions (1)' })).toBeVisible();
});

it('preserves comment drafts for a linked issue after a failed host request', async () => {
  request.mockImplementation(async (path: string) => {
    if (path.includes('/pull-requests')) {
      return {
        links: [
          { url: 'https://github.com/a/b/issues/11', number: 11, kind: 'issue', repository: { owner: 'a', name: 'b', host: 'github.com', kind: 'github' } },
        ],
      };
    }
    return {};
  });
  action.mockImplementation(async (_thread: string, op: string) => {
    if (op === 'show') return { data: { title: 'Track bug', body: 'Repro steps', state: 'open' } };
    if (op === 'cleanup') return { suggestions: [] };
    return { data: [] };
  });

  render(<PullRequestsPanel threadId="thread" />);
  fireEvent.click(await screen.findByRole('button', { name: 'a/b · Issues #11' }));
  await screen.findByRole('heading', { name: /#11 Track bug/ });
  action.mockRejectedValueOnce(new Error('Host unavailable'));
  fireEvent.change(screen.getByLabelText('Comment'), { target: { value: 'Keep this draft' } });
  fireEvent.click(screen.getByRole('button', { name: /^Comment$/ }));
  await screen.findByRole('button', { name: 'Why it failed' });
  expect(screen.getByDisplayValue('Keep this draft')).toBeTruthy();
});

it('remembers the state filter per browser, sends state to host list, and keeps All pull requests in the dock', async () => {
  render(<PullRequestsPanel threadId="thread" />);
  await screen.findByRole('button', { name: /#42.*Review me/ });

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
  expect(await screen.findByText('Merged · 1 PR')).toBeVisible();
  expect(screen.getByRole('button', { name: '#99 Merged cleanup' })).toBeVisible();

  // Clicking All PRs opens the list inside the dock with an explicit Open in new page link and horizontal scroll filter strip
  fireEvent.click(screen.getByRole('button', { name: 'All PRs' }));
  const dockAll = await screen.findByTestId('pr-dock-all');
  expect(within(dockAll).getByRole('link', { name: 'Open in new page' })).toHaveAttribute('href', '/pull-requests');
  expect(await within(dockAll).findByText('Open · 1 PR')).toBeVisible();
  expect(within(dockAll).getByText('Review me')).toBeVisible();
  const filterStrip = dockAll.querySelector('.pr-pills-strip.git-hscroll');
  expect(filterStrip).not.toBeNull();
  expect(within(filterStrip as HTMLElement).getByRole('group', { name: 'Filters' })).toHaveClass('pr-pills');
});
