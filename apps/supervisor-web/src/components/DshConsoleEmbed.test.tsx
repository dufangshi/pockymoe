import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { DshConsoleEmbed, DshConsoleSheet } from './DshConsoleEmbed';

const previewMock = vi.hoisted(() => ({
  openDevicePortPreview: vi.fn(),
}));

vi.mock('../lib/portPreview', () => ({
  openDevicePortPreview: previewMock.openDevicePortPreview,
}));

describe('DshConsoleEmbed', () => {
  beforeEach(() => {
    previewMock.openDevicePortPreview.mockReset();
  });

  it('embeds the loopback console proxy locally without tokens in the URL or popup windows', async () => {
    const windowOpen = vi.spyOn(window, 'open');
    const openConsole = vi.fn(async () => ({ port: 4242, path: '/' }));
    try {
      render(
        <DshConsoleEmbed
          openConsole={openConsole}
          showToolbar
        />,
      );
      const frame = await screen.findByTitle('DeepSeek Harness console');
      expect(frame.tagName).toBe('IFRAME');
      expect(frame).toHaveAttribute('src', 'http://localhost:4242/');
      expect(frame.getAttribute('src')).not.toContain('token=');
      expect(windowOpen).not.toHaveBeenCalled();

      fireEvent.click(screen.getByRole('button', { name: 'Reload console' }));
      await waitFor(() => expect(openConsole).toHaveBeenCalledTimes(2));
    } finally {
      windowOpen.mockRestore();
    }
  });

  it('uses EmbeddedPreview with the embeddable owner-only mapping on Relay devices', async () => {
    previewMock.openDevicePortPreview.mockResolvedValue({
      url: 'https://preview.example.test/?__rc_launch=one-time',
    });
    const openConsole = vi.fn(async () => ({
      port: 4242,
      path: '/',
      mappingId: 'map-dsh-1',
      leaseId: 'lease-1',
      expiresAt: Date.now() + 60_000,
    }));

    render(<DshConsoleEmbed openConsole={openConsole} deviceId="dev-1" />);

    const frame = await screen.findByTitle('DeepSeek Harness console');
    expect(frame.tagName).toBe('IFRAME');
    expect(frame).toHaveAttribute(
      'src',
      'https://preview.example.test/?__rc_launch=one-time',
    );
    expect(previewMock.openDevicePortPreview).toHaveBeenCalledWith(
      'dev-1',
      'map-dsh-1',
      '/',
      expect.any(AbortSignal),
      expect.objectContaining({ leaseId: 'lease-1' }),
    );
  });

  it('shows an error mark with retry when opening the console fails', async () => {
    const openConsole = vi
      .fn()
      .mockRejectedValueOnce(new Error('DSH console did not start'))
      .mockResolvedValueOnce({ port: 4343, path: '/' });

    render(<DshConsoleEmbed openConsole={openConsole} />);

    expect(
      await screen.findByText('DeepSeek Harness console is unavailable.'),
    ).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: 'Why it is unavailable' }));
    const bubble = screen.getByRole('dialog', { name: 'Why it is unavailable' });
    expect(bubble).toHaveTextContent('DSH console did not start');
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));

    const frame = await screen.findByTitle('DeepSeek Harness console');
    expect(frame).toHaveAttribute('src', 'http://localhost:4343/');
  });

  it('opens a full-screen sheet on phones with a clear close control and closes on click', async () => {
    const originalWidth = window.innerWidth;
    Object.defineProperty(window, 'innerWidth', { value: 390, configurable: true });
    const onClose = vi.fn();
    try {
      render(
        <DshConsoleSheet
          open
          onClose={onClose}
          openConsole={async () => ({ port: 4444, path: '/' })}
        />,
      );
      const sheet = await screen.findByTestId('dsh-console-sheet');
      expect(sheet).toBeVisible();
      expect(await screen.findByTitle('DeepSeek Harness console')).toHaveAttribute(
        'src',
        'http://localhost:4444/',
      );
      fireEvent.click(screen.getByRole('button', { name: 'Close console' }));
      expect(onClose).toHaveBeenCalledOnce();
    } finally {
      Object.defineProperty(window, 'innerWidth', { value: originalWidth, configurable: true });
    }
  });
});
