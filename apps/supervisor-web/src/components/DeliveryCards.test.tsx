// @vitest-environment jsdom
import { fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { Delivery } from '../lib/deliveries';
import { DeliveryCards, groupDeliveries } from './DeliveryCards';

const file = (id: number, path: string, snapshot = false): Delivery => ({
  id: `d${id}`, revision: id, turnId: 't', createdAt: new Date(2026, 11, 28, 2, id).toISOString(), path, snapshot, kind: 'file', presentation: 'preview',
});
const show = (items: Delivery[]) => {
  const open = vi.fn(), add = vi.fn();
  render(<DeliveryCards items={items} adapter={null} threadId="t" root="/w" device="local" open={open} add={add} mode="smart" changeMode={() => {}} latest={false} web />);
  return { open, add };
};
beforeEach(() => { vi.useFakeTimers({ toFake: ['Date'], now: new Date(2026, 11, 28, 16) }); });
afterEach(() => { vi.useRealTimers(); });

it('groups repeated deliveries of one file, newest first', () => {
  const groups = groupDeliveries([file(5, '/w/a.md'), file(4, '/w/b.md'), file(3, '/w/a.md'), file(2, '/w/sub/a.md')]);
  expect(groups.map(group => group.map(item => item.id))).toEqual([['d5', 'd3'], ['d4'], ['d2']]);
});

it('keeps one row per file and unfolds its earlier versions', () => {
  const { open, add } = show([file(9, '/w/a.md'), file(8, '/w/a.md', true), file(7, '/w/a.md')]);
  expect(screen.getAllByTitle(/Open current file/)).toHaveLength(1);
  const history = screen.getByRole('button', { name: /3 updates/ });
  expect(history.getAttribute('aria-expanded')).toBe('false');
  expect(screen.queryByRole('group')).toBeNull();
  fireEvent.click(history);
  const earlier = within(screen.getByRole('group', { name: 'Earlier versions' }));
  // Only the version whose copy was kept offers something to do.
  expect(earlier.getAllByRole('button')).toHaveLength(1);
  expect(document.querySelectorAll('.delivery-earlier time')).toHaveLength(1);
  fireEvent.click(screen.getByTitle(/Open current file/));
  expect(open.mock.calls[0]![0].id).toBe('d9');
  fireEvent.click(screen.getByRole('button', { name: /More actions/ }));
  fireEvent.click(screen.getByRole('menuitem', { name: 'Add file to draft' }));
  expect(add).toHaveBeenCalledWith('/w/a.md');
});

it('folds a long list of files behind one row', () => {
  show(Array.from({ length: 7 }, (_, index) => file(20 - index, `/w/${index}.md`)));
  expect(screen.getAllByTitle(/Open current file/)).toHaveLength(3);
  fireEvent.click(screen.getByRole('button', { name: '4 more' }));
  expect(screen.getAllByTitle(/Open current file/)).toHaveLength(7);
  fireEvent.click(screen.getByRole('button', { name: 'Show fewer' }));
  expect(screen.getAllByTitle(/Open current file/)).toHaveLength(3);
});

it('writes the day for a delivery that is not from today', () => {
  vi.setSystemTime(new Date(2026, 11, 29, 9));
  show([file(9, '/w/a.md')]);
  expect(document.querySelector('.delivery-row time')!.textContent).toMatch(/12\/28/);
});
