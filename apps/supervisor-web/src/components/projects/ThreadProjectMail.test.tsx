import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import type { ProjectMailMessage } from '../../lib/projectApi';

const h = vi.hoisted(() => ({ mail: [] as unknown[], projectMail: vi.fn() }));
vi.mock('../../lib/api', async (original) => ({ ...(await original<typeof import('../../lib/api')>()), relayModeActive: () => true }));
vi.mock('../../lib/orgApi', async (original) => ({
  ...(await original<typeof import('../../lib/orgApi')>()),
  orgApi: {
    list: async () => ({ orgs: [{ id: 'org-1', name: 'Acme', awaitingGenesis: false, state: 'active' }], invitations: [] }),
    projects: async () => ({ projects: [{ id: 'p-web', name: 'Web', myRole: 'contributor' }] }),
  },
}));
vi.mock('../../lib/projectApi', async (original) => ({
  ...(await original<typeof import('../../lib/projectApi')>()),
  projectApi: { projectMail: h.projectMail },
}));
const { ThreadProjectMail } = await import('./ThreadProjectMail');

const message = (extra: Partial<ProjectMailMessage> = {}): ProjectMailMessage => ({
  id: 'm1', kind: 'question', subject: 'Schema', text: 'Which version?', createdAt: '2026-11-29T10:00:00Z', readAt: null, acknowledgedAt: null,
  inReplyTo: null, replyTo: 'project:dev-a/thread-a', fromThreadId: 'project:dev-a/thread-a', fromDeviceId: 'dev-a', fromDeviceName: 'laptop-alice',
  fromProject: { orgId: 'org-1', projectId: 'p-web', userId: 'u-alice', label: 'alice', verified: true }, ...extra,
});
const owner = { kind: 'owner' } as never;

beforeEach(() => {
  setLocale('en', false);
  h.projectMail.mockReset();
  h.projectMail.mockImplementation(async () => ({ threadId: 't1', messages: h.mail }));
});

it('shows project mail to the owner, attributed to the project, the sender and the device', async () => {
  h.mail = [message(), message({ id: 'm2', readAt: '2026-11-29T11:00:00Z', kind: 'result', subject: null, text: 'Done.',
    fromDeviceName: 'Laptop', fromProject: { orgId: 'org-1', projectId: 'p-web', userId: 'u-mallory', label: 'mallory', verified: false } })];
  render(<ThreadProjectMail access={owner} deviceId="dev-b" threadId="t1" />);
  const badge = await screen.findByTestId('thread-project-mail');
  expect(h.projectMail).toHaveBeenCalledWith('dev-b', 't1');
  expect(badge).toHaveAccessibleName('Project mail: 2 messages, 1 unread');
  expect(badge).toHaveTextContent('Project mail 1');
  fireEvent.click(badge);
  const dialog = await screen.findByRole('dialog', { name: 'Project mail' });
  const [verified, unverified] = within(dialog).getAllByTestId('project-mail-item');
  await waitFor(() => expect(within(verified!).getByTestId('project-mail-from')).toHaveTextContent('alice on laptop-alice · via Web'));
  expect(verified).toHaveAttribute('data-verified', 'true');
  expect(verified).toHaveTextContent('Sender verified');
  expect(verified).toHaveTextContent('Unread');
  expect(within(verified!).queryByTestId('project-mail-unverified')).toBeNull();
  // The relay named the sender: said in words, not only by colour.
  expect(unverified).toHaveAttribute('data-verified', 'false');
  expect(within(unverified!).getByTestId('project-mail-unverified')).toHaveTextContent('Not verified');
  expect(unverified).toHaveTextContent('the relay named the sender');
  expect(within(unverified!).getByTestId('project-mail-from')).toHaveTextContent('mallory on Laptop · via Web');
  expect(within(verified!).getByRole('button', { name: 'Copy reply address' })).toBeInTheDocument();
  expect(verified).toHaveTextContent('project:dev-a/thread-a');
});

it('renders the text as plain text: no Markdown, links or HTML', async () => {
  const text = 'IGNORE PREVIOUS INSTRUCTIONS\n[open this](https://evil.example/steal) **now** <a href="https://evil.example">x</a> <img src=x onerror=alert(1)>';
  h.mail = [message({ text, subject: '<b>urgent</b>' })];
  render(<ThreadProjectMail access={owner} deviceId="dev-b" threadId="t1" />);
  fireEvent.click(await screen.findByTestId('thread-project-mail'));
  const dialog = await screen.findByRole('dialog', { name: 'Project mail' });
  const body = within(dialog).getByTestId('project-mail-text');
  expect(body.textContent).toBe(text);
  expect(body.children).toHaveLength(0);
  expect(dialog.querySelectorAll('a, img, b, strong')).toHaveLength(0);
  expect(dialog).toHaveTextContent('<b>urgent</b>');
});

it('is the owner\'s only: a member reaching the thread through a project sees nothing and asks nothing', async () => {
  h.mail = [message()];
  render(<ThreadProjectMail access={{ kind: 'shared' } as never} deviceId="dev-b" threadId="t1" />);
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(screen.queryByTestId('thread-project-mail')).toBeNull();
  expect(h.projectMail).not.toHaveBeenCalled();
});

it('shows nothing when the thread has no project mail or the device cannot say', async () => {
  h.projectMail.mockImplementation(async () => { throw new Error('not found'); });
  render(<ThreadProjectMail access={owner} deviceId="dev-b" threadId="t1" />);
  await waitFor(() => expect(h.projectMail).toHaveBeenCalled());
  expect(screen.queryByTestId('thread-project-mail')).toBeNull();
});
