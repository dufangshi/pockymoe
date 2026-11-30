import { act, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { observeSessionActor } from './sessionActor';
import {
  clearDeviceResourceCache,
  fetchDeviceResource,
  markDeviceResourceCacheStale,
  onDeviceResourceCacheClear,
  prefetchDeviceResource,
  useDeviceResource,
} from './useDeviceResource';

afterEach(() => {
  clearDeviceResourceCache();
});

function Probe({
  deviceId,
  resource = 'test/resource',
  fetcher,
  enabled = true,
  onResult,
}: {
  deviceId: string | null;
  resource?: string;
  fetcher: () => Promise<string>;
  enabled?: boolean;
  onResult?: (result: ReturnType<typeof useDeviceResource<string>>) => void;
}) {
  const result = useDeviceResource(deviceId, resource, fetcher, { enabled });
  onResult?.(result);
  return (
    <div>
      <span data-testid="loading">{String(result.loading)}</span>
      <span data-testid="refreshing">{String(result.refreshing)}</span>
      <span data-testid="data">{result.data ?? ''}</span>
      <span data-testid="error">{result.error instanceof Error ? result.error.message : result.error ? String(result.error) : ''}</span>
      <button type="button" onClick={() => void result.reload()}>reload</button>
    </div>
  );
}

describe('useDeviceResource', () => {
  it('returns fresh cached data immediately without issuing a duplicate fetch, and revalidates once stale', async () => {
    let resolveSecond!: (value: string) => void;
    const fetcher = vi.fn<() => Promise<string>>()
      .mockResolvedValueOnce('first-value')
      .mockImplementationOnce(() => new Promise(resolve => { resolveSecond = resolve; }));

    const first = render(<Probe deviceId="dev-a" fetcher={fetcher} />);
    expect(screen.getByTestId('loading')).toHaveTextContent('true');
    expect(screen.getByTestId('data')).toHaveTextContent('');
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('first-value'));
    expect(screen.getByTestId('loading')).toHaveTextContent('false');
    expect(fetcher).toHaveBeenCalledTimes(1);
    first.unmount();

    // Fresh remount hits cache synchronously with zero extra network round trips.
    const second = render(<Probe deviceId="dev-a" fetcher={fetcher} />);
    expect(screen.getByTestId('data')).toHaveTextContent('first-value');
    expect(screen.getByTestId('loading')).toHaveTextContent('false');
    expect(screen.getByTestId('refreshing')).toHaveTextContent('false');
    expect(fetcher).toHaveBeenCalledTimes(1);
    second.unmount();

    // Once stale, remounting still shows cached data synchronously while refreshing in background.
    markDeviceResourceCacheStale('dev-a', 'test/resource');
    render(<Probe deviceId="dev-a" fetcher={fetcher} />);
    expect(screen.getByTestId('data')).toHaveTextContent('first-value');
    expect(screen.getByTestId('loading')).toHaveTextContent('false');
    expect(screen.getByTestId('refreshing')).toHaveTextContent('true');
    expect(fetcher).toHaveBeenCalledTimes(2);

    await act(async () => { resolveSecond('fresh-value'); });
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('fresh-value'));
    expect(screen.getByTestId('refreshing')).toHaveTextContent('false');
  });

  it('prefetchDeviceResource warms cache once, joins in-flight reads, and swallows errors silently', async () => {
    let resolvePrefetch!: (value: string) => void;
    const fetcher = vi.fn(() => new Promise<string>(resolve => { resolvePrefetch = resolve; }));

    prefetchDeviceResource('dev-a', 'test/resource', fetcher);
    expect(fetcher).toHaveBeenCalledTimes(1);

    // A mount while prefetch is still in flight joins the same promise without starting a second request.
    const view = render(<Probe deviceId="dev-a" fetcher={fetcher} />);
    expect(fetcher).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('loading')).toHaveTextContent('true');

    await act(async () => { resolvePrefetch('prefetched-value'); });
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('prefetched-value'));
    view.unmount();

    // A second prefetch or fetchDeviceResource while fresh does not issue another request.
    prefetchDeviceResource('dev-a', 'test/resource', fetcher);
    await expect(fetchDeviceResource('dev-a', 'test/resource', fetcher)).resolves.toBe('prefetched-value');
    expect(fetcher).toHaveBeenCalledTimes(1);

    // Failed prefetch does not reject unhandled or poison the next mount.
    const failing = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce('recovered');
    prefetchDeviceResource('dev-b', 'test/resource', failing);
    await act(async () => { await Promise.resolve(); });
    render(<Probe deviceId="dev-b" fetcher={failing} />);
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('recovered'));
  });

  it('deduplicates concurrent mounts for the same device and resource key', async () => {
    let resolveFetch!: (value: string) => void;
    const fetcher = vi.fn(() => new Promise<string>(resolve => { resolveFetch = resolve; }));

    render(
      <>
        <Probe deviceId="dev-a" fetcher={fetcher} />
        <Probe deviceId="dev-a" fetcher={fetcher} />
      </>,
    );
    expect(fetcher).toHaveBeenCalledTimes(1);
    await act(async () => { resolveFetch('shared-answer'); });
    await waitFor(() => {
      expect(screen.getAllByTestId('data').map(node => node.textContent)).toEqual(['shared-answer', 'shared-answer']);
    });
  });

  it('isolates data strictly per device and never leaks one device into another', async () => {
    let resolveB!: (value: string) => void;
    const fetchA = vi.fn(async () => 'value-of-A');
    const fetchB = vi.fn(() => new Promise<string>(resolve => { resolveB = resolve; }));

    const view = render(<Probe deviceId="dev-a" fetcher={fetchA} />);
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('value-of-A'));

    view.rerender(<Probe deviceId="dev-b" fetcher={fetchB} />);
    // Immediately switches to loading with empty data — never displays A's value for B.
    expect(screen.getByTestId('data')).toHaveTextContent('');
    expect(screen.getByTestId('loading')).toHaveTextContent('true');

    await act(async () => { resolveB('value-of-B'); });
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('value-of-B'));
  });

  it('keeps cached data undisturbed on a background refresh failure, but surfaces reader-initiated reload errors', async () => {
    const fetcher = vi.fn<() => Promise<string>>()
      .mockResolvedValueOnce('cached-ok')
      .mockRejectedValueOnce(new Error('background offline'))
      .mockRejectedValueOnce(new Error('manual offline'));

    const first = render(<Probe deviceId="dev-a" fetcher={fetcher} />);
    await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('cached-ok'));
    first.unmount();

    // Background refresh fails silently while keeping cached data.
    markDeviceResourceCacheStale('dev-a', 'test/resource');
    render(<Probe deviceId="dev-a" fetcher={fetcher} />);
    expect(screen.getByTestId('data')).toHaveTextContent('cached-ok');
    await waitFor(() => expect(screen.getByTestId('refreshing')).toHaveTextContent('false'));
    expect(screen.getByTestId('data')).toHaveTextContent('cached-ok');
    expect(screen.getByTestId('error')).toHaveTextContent('');

    // Explicit reload keeps cached data AND surfaces the error.
    screen.getByRole('button', { name: 'reload' }).click();
    await waitFor(() => expect(screen.getByTestId('error')).toHaveTextContent('manual offline'));
    expect(screen.getByTestId('data')).toHaveTextContent('cached-ok');
  });

  it('drops cached entries when the account signs out or changes', async () => {
    observeSessionActor('user-1');
    const cleared = vi.fn();
    const stop = onDeviceResourceCacheClear(cleared);
    try {
      const fetcher = vi.fn<() => Promise<string>>()
        .mockResolvedValueOnce('secret-of-user-1')
        .mockImplementationOnce(() => new Promise(() => {}));

      const first = render(<Probe deviceId="dev-a" fetcher={fetcher} />);
      await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent('secret-of-user-1'));
      first.unmount();

      act(() => observeSessionActor(null));
      expect(cleared).toHaveBeenCalled();

      render(<Probe deviceId="dev-a" fetcher={fetcher} />);
      expect(screen.getByTestId('data')).toHaveTextContent('');
      expect(screen.getByTestId('loading')).toHaveTextContent('true');
    } finally {
      stop();
    }
  });

  it('evicts the oldest entries when exceeding the cache bound', async () => {
    for (let i = 0; i < 130; i += 1) {
      const view = render(<Probe deviceId={`dev-${i}`} fetcher={async () => `v-${i}`} />);
      await waitFor(() => expect(screen.getByTestId('data')).toHaveTextContent(`v-${i}`));
      view.unmount();
    }
    // Entry 0 was evicted; remounting dev-0 starts loading again.
    render(<Probe deviceId="dev-0" fetcher={() => new Promise(() => {})} />);
    expect(screen.getByTestId('data')).toHaveTextContent('');
    expect(screen.getByTestId('loading')).toHaveTextContent('true');
  });
});
