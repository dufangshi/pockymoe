import { render, screen, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { loadPortMappings, openDevicePortPreview } from '../lib/portPreview';
import { shouldPresent, type Delivery } from '../lib/deliveries';
import { SitePreview } from './SitePreview';

vi.mock('../lib/portPreview', () => ({ loadPortMappings: vi.fn(), openDevicePortPreview: vi.fn() }));

const site = {
  id: 'v1',
  kind: 'site',
  threadId: 'thread',
  revision: 1,
  createdAt: 'now',
  presentation: 'web',
  mappingId: 'mapped',
  port: 4013,
  path: '/dashboard',
  turnId: 'turn',
  snapshot: false,
} as const;

it('does not grant an ordinary mapping, a reassigned site or a stale card automatic access', async () => {
  setLocale('en');
  const mapping = { id: 'mapped', port: 4013, label: 'Site', createdAt: 'now', threadId: 'thread', embed: true };
  const load = vi.mocked(loadPortMappings);
  load.mockResolvedValue([{ mappings: [mapping] }, { available: true }]);
  const props = { deviceId: 'device', threadId: 'thread', manage: vi.fn(), managerOpen: false };
  const view = render(<SitePreview {...props} />);
  await screen.findByText('Site · 4013');
  expect(openDevicePortPreview).not.toHaveBeenCalled();
  for (const patch of [{ threadId: 'other' }, { port: 4014 }, { embed: false }]) {
    load.mockResolvedValue([{ mappings: [{ ...mapping, ...patch }] }, { available: true }]);
    view.rerender(<SitePreview {...props} delivery={{ ...site }} />);
    await screen.findByText('This preview is no longer available.');
    expect(openDevicePortPreview).not.toHaveBeenCalled();
  }
  load.mockResolvedValue([{ mappings: [mapping] }, { available: true }]);
  vi.mocked(openDevicePortPreview).mockResolvedValue({ url: 'https://preview.example.test/' });
  view.rerender(<SitePreview {...props} delivery={site} />);
  await waitFor(() =>
    expect(openDevicePortPreview).toHaveBeenCalledWith(
      'device',
      'mapped',
      '/dashboard',
      expect.any(AbortSignal),
      undefined
    )
  );
});

it('respects file presentation intent and browser preferences', () => {
  const file: Delivery = { ...site, kind: 'file', presentation: 'auto', path: 'design.html' };
  expect(shouldPresent(file, 'smart')).toBe(true);
  expect(shouldPresent(file, 'explicit')).toBe(false);
  expect(shouldPresent({ ...file, path: 'main.rs' }, 'smart')).toBe(false);
  expect(shouldPresent({ ...file, presentation: 'card' }, 'smart')).toBe(false);
  expect(shouldPresent({ ...file, presentation: 'canvas' }, 'explicit')).toBe(true);
  expect(shouldPresent(site, 'cards')).toBe(false);
});
