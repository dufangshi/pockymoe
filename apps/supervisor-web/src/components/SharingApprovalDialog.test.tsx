import { act, fireEvent, render, screen } from '@testing-library/react';
import { expect, it } from 'vitest';
import { SharingApprovalDialog } from './SharingApprovalDialog';
import { requestGrantReview } from '../lib/sharingApproval';

const description = 'Device: Laptop (device-id)\nScope: thread /thread-123\nAccess: read, none; create threads: false\nExpiry: no expiry\nRecipient: Alice';
it('shows the exact grant fields and signs only on an explicit click', async () => {
  render(<SharingApprovalDialog />);
  let result!: Promise<boolean>;
  act(() => { result = requestGrantReview({ description }); });
  for (const field of ['Laptop (device-id)', 'thread-123', 'read, none', 'no expiry', 'Alice'])
    expect(screen.getByRole('dialog')).toHaveTextContent(field);
  let completed = false;
  void result.then(() => { completed = true; });
  await act(async () => { await Promise.resolve(); });
  expect(completed).toBe(false);
  fireEvent.click(screen.getByRole('button', { name: 'Sign and share' }));
  expect(await result).toBe(true);
});
it('cancels without authorizing', async () => {
  render(<SharingApprovalDialog />);
  let result!: Promise<boolean>;
  act(() => { result = requestGrantReview({ description }); });
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(await result).toBe(false);
});
it('fails closed when the confirmation UI is unavailable', async () => {
  expect(await requestGrantReview({ description })).toBe(false);
});
it('asks again for the next queued grant', async () => {
  render(<SharingApprovalDialog />);
  let first!: Promise<boolean>, second!: Promise<boolean>;
  act(() => {
    first = requestGrantReview({ description });
    second = requestGrantReview({ description: 'Recipient: Bob' });
  });
  fireEvent.click(screen.getByRole('button', { name: 'Sign and share' }));
  expect(await first).toBe(true);
  expect(screen.getByRole('dialog')).toHaveTextContent('Bob');
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(await second).toBe(false);
});
it('describes the grant in words, lists changed fields and folds the signed content', async () => {
  const summary = {
    device: { name: 'zzq docker', id: 'device-1' },
    recipient: { name: 'Alice', userId: 'user-1' },
    scope: 'device' as const, workspaceScope: 'all' as const, workspaceCount: 0,
    threadAccess: 'control' as const, workspaceAccess: 'read' as const,
    canCreateThreads: false, ownProfile: false, expiresAt: null,
  };
  const before = { ...summary, threadAccess: 'read' as const };
  render(<SharingApprovalDialog />);
  let result!: Promise<boolean>;
  act(() => {
    result = requestGrantReview({
      description: '{"workspaceScope":"all","grantee":{"userId":"user-1"}}',
      summary: { ...summary, changes: [{ field: 'threadAccess', before, after: summary }] },
    });
  });
  const dialog = screen.getByRole('dialog');
  expect(dialog).toHaveTextContent('Allow Alice to use zzq docker');
  for (const text of ['The whole device, all workspaces', 'Read, send messages and control', 'Read files', 'Not allowed', 'No expiry'])
    expect(dialog).toHaveTextContent(text);
  expect(dialog).toHaveTextContent('Conversations' + 'Read only → Read, send messages and control');
  const details = dialog.querySelector('details')!;
  expect(details.open).toBe(false);
  expect(details).toHaveTextContent('"workspaceScope":"all"');
  fireEvent.click(screen.getByRole('button', { name: 'Sign and share' }));
  expect(await result).toBe(true);
});

it('says a grant gives their own sign-ins and that it is not a security boundary', async () => {
  const summary = {
    device: { name: 'build box', id: 'device-1' },
    recipient: { name: 'Bob', userId: 'user-2' },
    scope: 'device' as const, workspaceScope: 'all' as const, workspaceCount: 0,
    threadAccess: 'control' as const, workspaceAccess: 'write' as const,
    canCreateThreads: true, ownProfile: true, expiresAt: null,
  };
  render(<SharingApprovalDialog />);
  let result!: Promise<boolean>;
  act(() => { result = requestGrantReview({ description: '{"version":2,"ownProfile":true}', summary }); });
  expect(screen.getByTestId('grant-review-own-profile')).toHaveTextContent('Their own sign-ins' + 'Yes. Not a security boundary.');
  const boundary = screen.getByTestId('grant-review-boundary');
  expect(boundary).toHaveTextContent('It is not a security boundary.');
  expect(boundary).toHaveTextContent('Give a setup only to someone you would trust with your own sign-ins.');
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(await result).toBe(false);
});

it('names a removed own-profile as a change, and has no boundary note without one', async () => {
  const after = {
    device: { name: 'build box', id: 'device-1' },
    recipient: { name: 'Bob', userId: 'user-2' },
    scope: 'device' as const, workspaceScope: 'all' as const, workspaceCount: 0,
    threadAccess: 'read' as const, workspaceAccess: 'read' as const,
    canCreateThreads: true, ownProfile: false, expiresAt: null,
  };
  const before = { ...after, threadAccess: 'control' as const, ownProfile: true };
  render(<SharingApprovalDialog />);
  let result!: Promise<boolean>;
  act(() => { result = requestGrantReview({ description: '{}', summary: { ...after, changes: [{ field: 'ownProfile', before, after }] } }); });
  expect(screen.queryByTestId('grant-review-boundary')).toBeNull();
  expect(screen.getByRole('dialog')).toHaveTextContent('Their own sign-ins' + 'Yes. Not a security boundary. → No');
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(await result).toBe(false);
});
