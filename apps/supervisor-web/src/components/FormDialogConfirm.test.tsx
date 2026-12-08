import { useState } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { confirmAsync } from '@pockymoe/thread-ui';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { FormDialog } from './FormDialog';

afterEach(() => {
  cleanup();
  document.querySelectorAll('[data-confirm-dialog]').forEach(el => el.remove());
});

function NestedConfirmHarness({ onParentClose, onDecision }: {
  onParentClose: () => void;
  onDecision: (confirmed: boolean) => void;
}) {
  const [open, setOpen] = useState(true);
  if (!open) return null;
  return (
    <FormDialog
      secondary
      title="Stashes"
      onClose={() => {
        setOpen(false);
        onParentClose();
      }}
    >
      <button
        type="button"
        onClick={() => {
          void confirmAsync({
            title: 'Drop stash permanently',
            description: 'Permanently drop stash@{0}?',
            confirmLabel: 'Drop',
            tone: 'danger',
          }).then(onDecision);
        }}
      >
        Drop stash
      </button>
    </FormDialog>
  );
}

describe('Nested ConfirmDialog above FormDialog (G2-01)', () => {
  it('stacks above FormDialog, traps focus, closes only ConfirmDialog on first Escape, and accepts confirm clicks', async () => {
    setLocale('en');
    const onParentClose = vi.fn();
    const onDecision = vi.fn();

    render(<NestedConfirmHarness onParentClose={onParentClose} onDecision={onDecision} />);

    const parentDialog = screen.getByRole('dialog', { name: 'Stashes' });
    const dropTrigger = within(parentDialog).getByRole('button', { name: 'Drop stash' });
    dropTrigger.focus();
    fireEvent.click(dropTrigger);

    // confirmAsync is awaited, so it mounts in the prompt layer above every
    // window (docs/ui-principles.md §4), with pointer-events: auto.
    const confirmDialog = await screen.findByRole('dialog', { name: 'Drop stash permanently' });
    const confirmLayer = confirmDialog.closest<HTMLElement>('[data-confirm-dialog="true"]')!;
    expect(confirmLayer).not.toBeNull();
    const promptLayer = confirmLayer.closest<HTMLElement>('[data-prompt-layer]')!;
    expect(promptLayer).not.toBeNull();
    expect(Number(promptLayer.style.zIndex)).toBeGreaterThan(130);
    expect(confirmLayer.style.pointerEvents).toBe('auto');

    // Initial focus lands on Cancel inside ConfirmDialog (not yanked back into FormDialog).
    const cancelBtn = within(confirmDialog).getByRole('button', { name: 'Cancel' });
    await waitFor(() => expect(document.activeElement).toBe(cancelBtn));

    // First Escape closes ONLY ConfirmDialog; FormDialog stays open underneath.
    fireEvent.keyDown(cancelBtn, { key: 'Escape', bubbles: true });
    await waitFor(() => expect(onDecision).toHaveBeenCalledWith(false));
    expect(screen.queryByRole('dialog', { name: 'Drop stash permanently' })).toBeNull();
    expect(screen.getByRole('dialog', { name: 'Stashes' })).toBeVisible();
    expect(onParentClose).not.toHaveBeenCalled();

    // Open confirm a second time and click Confirm -> resolves true without dismissing FormDialog via pointerDownOutside.
    fireEvent.click(dropTrigger);
    const confirmDialog2 = await screen.findByRole('dialog', { name: 'Drop stash permanently' });
    const confirmBtn = within(confirmDialog2).getByRole('button', { name: 'Drop' });
    fireEvent.pointerDown(confirmBtn);
    fireEvent.click(confirmBtn);
    await waitFor(() => expect(onDecision).toHaveBeenLastCalledWith(true));
    expect(screen.queryByRole('dialog', { name: 'Drop stash permanently' })).toBeNull();
    expect(screen.getByRole('dialog', { name: 'Stashes' })).toBeVisible();
    expect(onParentClose).not.toHaveBeenCalled();

    // Pressing Escape when ConfirmDialog is closed now closes FormDialog.
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape', bubbles: true });
    await waitFor(() => expect(onParentClose).toHaveBeenCalledTimes(1));
  });
});
