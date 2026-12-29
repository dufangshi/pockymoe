import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ThreadDto } from '@pockymoe/shared';
import { SideChatsControl } from './SideChatsControl';

const rows = [
  { id: 's1', title: 'Why is the cache cold?', status: 'idle', updatedAt: new Date().toISOString(), workspaceId: 'w' },
  { id: 's2', title: 'What does step 3 do?', status: 'running', updatedAt: new Date().toISOString(), workspaceId: 'w' },
] as ThreadDto[];

describe('SideChatsControl', () => {
  it('asks, reopens and lists side chats with their count', async () => {
    const onAsk = vi.fn(), onOpen = vi.fn();
    render(<SideChatsControl count={2} activeId="s1" load={() => Promise.resolve(rows)} onAsk={onAsk} onOpen={onOpen} onDelete={vi.fn()} />);
    const trigger = screen.getByTestId('side-chats-trigger');
    expect(trigger.getAttribute('aria-label')).toBe('Side chats · 2');
    fireEvent.click(trigger);
    const menu = await screen.findByTestId('side-chats-menu');
    await waitFor(() => expect(within(menu).getByText('Why is the cache cold?')).toBeTruthy());
    expect(within(menu).getByText('Why is the cache cold?').closest('button')?.getAttribute('aria-current')).toBe('true');
    // A running side chat cannot be deleted.
    expect((menu.querySelector('[data-side-chat-delete="s2"]') as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(menu).getByText('What does step 3 do?'));
    expect(onOpen).toHaveBeenCalledWith(rows[1]);
    fireEvent.click(trigger);
    fireEvent.click(await screen.findByText('Ask in side chat'));
    expect(onAsk).toHaveBeenCalledOnce();
    expect(screen.queryByTestId('side-chats-menu')).toBeNull();
  });

  it('keeps unconfirmed chats protected without claiming they are running', async () => {
    const recovering = { ...rows[1]!, status: 'recovering' as const };
    render(<SideChatsControl count={1} activeId={null} load={() => Promise.resolve([recovering])} onAsk={vi.fn()} onOpen={vi.fn()} onDelete={vi.fn()} />);
    fireEvent.click(screen.getByTestId('side-chats-trigger'));
    const menu = await screen.findByTestId('side-chats-menu');
    expect((await within(menu).findByRole('img')).getAttribute('data-status')).toBe('unknown');
    expect(menu.querySelector<HTMLButtonElement>('[data-side-chat-delete="s2"]')?.disabled).toBe(true);
  });

  it('confirms before deleting one', async () => {
    const onDelete = vi.fn(() => Promise.resolve());
    render(<SideChatsControl count={1} activeId={null} load={() => Promise.resolve(rows.slice(0, 1))} onAsk={vi.fn()} onOpen={vi.fn()} onDelete={onDelete} />);
    fireEvent.click(screen.getByTestId('side-chats-trigger'));
    const menu = await screen.findByTestId('side-chats-menu');
    await waitFor(() => expect(menu.querySelector('[data-side-chat-delete="s1"]')).toBeTruthy());
    fireEvent.click(menu.querySelector('[data-side-chat-delete="s1"]')!);
    fireEvent.click(await screen.findByRole('button', { name: 'Delete side chat' }));
    await waitFor(() => expect(onDelete).toHaveBeenCalledWith(rows[0]));
    await waitFor(() => expect(menu.querySelector('[data-side-chat-id="s1"]')).toBeNull());
  });
});
