import { useState } from 'react';
import { expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { FormDialog } from '../FormDialog';
import { ManagedObjectMenu } from './ManagedObjectMenu';

// The window traps focus and takes Esc on `document`; its menu is at the page root.
it('keeps the keyboard in a menu opened from a modal window, and Esc closes only the menu', async () => {
  const edit = vi.fn(), closed = vi.fn();
  function Window() {
    const [open, setOpen] = useState(true);
    return open ? (
      <FormDialog title="Templates" onClose={() => { closed(); setOpen(false); }}>
        <ManagedObjectMenu name="Research" items={[{ id: 'edit', label: 'Edit', onSelect: edit }, { id: 'delete', label: 'Delete', onSelect: vi.fn() }]} />
      </FormDialog>
    ) : null;
  }
  render(<Window />);
  const trigger = await screen.findByRole('button', { name: /Research/ });
  trigger.focus();
  fireEvent.click(trigger);
  const item = await screen.findByText('Edit');
  await waitFor(() => expect(item.closest('button')).toHaveFocus());
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' });
  expect(screen.getByText('Delete').closest('button')).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  expect(screen.queryByText('Edit')).toBeNull();
  expect(closed).not.toHaveBeenCalled();
  expect(trigger).toHaveFocus();
  fireEvent.click(trigger);
  fireEvent.click(await screen.findByText('Edit'));
  expect(edit).toHaveBeenCalledOnce();
  expect(closed).not.toHaveBeenCalled();
});
