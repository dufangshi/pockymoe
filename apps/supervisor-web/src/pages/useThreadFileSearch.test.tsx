import { renderHook } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { ApiError, searchThreadFiles } from '../lib/api';
import { useThreadFileSearch } from './useThreadFileSearch';

vi.mock('../lib/api', async (original) => ({ ...await original<typeof import('../lib/api')>(), searchThreadFiles: vi.fn() }));
const search = vi.mocked(searchThreadFiles);
afterEach(() => search.mockReset());
const hook = (enabled = true) => renderHook(() => useThreadFileSearch({ threadId: 't1', deviceId: 'd1', enabled })).result.current;
const signal = new AbortController().signal;

it('answers with the files of the thread', async () => {
  search.mockResolvedValue({ files: [{ path: 'src/cart.js' }, { nope: true }], truncated: false } as never);
  expect(await hook()!('ca', signal)).toEqual([{ path: 'src/cart.js' }]);
  expect(search).toHaveBeenCalledExactlyOnceWith('t1', 'ca', signal, 'd1');
});

it('is absent where the reader may not read files', () => {
  expect(hook(false)).toBeUndefined();
});

it('asks an older device, or one that refuses, only once', async () => {
  const find = hook()!;
  search.mockRejectedValue(new ApiError(404, { code: 'not_found', message: 'Route not found' } as never));
  expect(await find('c', signal)).toBeNull();
  expect(await find('ca', signal)).toBeNull();
  expect(search).toHaveBeenCalledOnce();
});

it('treats an answer that is not a list as an older device', async () => {
  const find = hook()!;
  search.mockResolvedValue('<!doctype html>' as never);
  expect(await find('c', signal)).toBeNull();
  await find('ca', signal);
  expect(search).toHaveBeenCalledOnce();
});

it('asks again after a dropped connection or a busy device', async () => {
  const find = hook()!;
  search.mockRejectedValueOnce(new TypeError('Failed to fetch'));
  await expect(find('c', signal)).rejects.toThrow();
  search.mockResolvedValue({ files: [{ path: 'a.js' }] } as never);
  expect(await find('ca', signal)).toEqual([{ path: 'a.js' }]);
});
