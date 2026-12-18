import { render, screen } from '@testing-library/react';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { MemoryRouter } from 'react-router-dom';
import { expect, it, vi } from 'vitest';
import { DeviceCard, type DeviceCardProps } from './DeviceCard';

vi.mock('../../components/DeviceMonitor', () => ({ CARD_POLL_MS: 60_000, DeviceMonitor: () => null }));
vi.mock('../../lib/api', () => ({ fetchAgentIsolation: vi.fn(async () => ({ device: false, workspaces: [] })) }));

const today = { range: 'today', generatedAt: '', totals: { turns: 0, completed: 0, failed: 0, interrupted: 0, avgDurationMs: 0, p50DurationMs: 0, inputTokens: 0, outputTokens: 0, cachedTokens: 0, costUsd: 0 }, daily: [], byModel: [], byWorkspace: [], longestThreads: [], activeThreads: 0, runningTurns: 0 } as DeviceCardProps['today'];
const props = (device: DeviceCardProps['device']): DeviceCardProps => ({ device, metric: undefined, today, history: [], counts: { running: 0, attention: 0, workspaces: 0, threads: 0 }, cacheLabel: '', partial: false, loading: false, skeleton: false, onUpdate: vi.fn(), menuItems: [] });
const threeHoursAgo = () => new Date(Date.now() - 3 * 3_600_000).toISOString();

it('says since when an offline device was seen, and shows no counts it never read', () => {
  setLocale('en', false);
  render(<MemoryRouter><DeviceCard {...props({ id: 'd', name: 'Linux Server', connected: false, lastSeenAt: threeHoursAgo() })} /></MemoryRouter>);
  const card = screen.getByRole('article', { name: 'Linux Server' });
  expect(card).toHaveTextContent('Offline · 3 hours ago');
  // A zero would claim the device has no threads: the figures are unknown.
  expect(card.querySelectorAll('.pd-counts b')).toHaveLength(4);
  for (const figure of Array.from(card.querySelectorAll('.pd-counts b'))) expect(figure).toHaveTextContent('—');
  expect(card.querySelectorAll('.pd-counts [data-status="unknown"]')).toHaveLength(2);
});

it('keeps the counts it read before the device went offline, and plain "Offline" without a last-seen time', () => {
  setLocale('en', false);
  render(<MemoryRouter><DeviceCard {...props({ id: 'd', name: 'NAS', connected: false, lastSeenAt: null, cachedAt: threeHoursAgo() })} /></MemoryRouter>);
  const card = screen.getByRole('article', { name: 'NAS' });
  expect(card.querySelector('.pd-last-seen')).toHaveTextContent(/^Offline$/);
  expect(card.querySelectorAll('.pd-counts [data-status="unknown"]')).toHaveLength(0);
  expect(card.querySelector('.pd-counts b')).toHaveTextContent('0');
});

it('shows no offline words on an online card', () => {
  setLocale('en', false);
  render(<MemoryRouter><DeviceCard {...props({ id: 'd', name: 'Mac', connected: true, lastSeenAt: null })} /></MemoryRouter>);
  expect(screen.getByRole('article', { name: 'Mac' }).querySelector('.pd-last-seen')).toBeNull();
});
