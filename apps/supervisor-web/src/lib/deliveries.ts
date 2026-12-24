import { useEffect, useRef, useState } from 'react';
import { ApiError, deviceRequest } from './api';
import { useScopedState } from '../pages/useScopedState';

export type Delivery = {
  id: string;
  revision: number;
  turnId: string | null;
  createdAt: string;
  path: string;
  snapshot: boolean;
} & (
  | { kind: 'file'; presentation: 'auto' | 'card' | 'source' | 'preview' | 'canvas' }
  | { kind: 'dock'; presentation: 'git' | 'schedules'; title: string }
  | { kind: 'site'; presentation: 'web'; mappingId: string; port: number }
);
export type DeliveryMode = 'smart' | 'explicit' | 'cards';
const preference = 'pockymoe.deliveryMode';
const empty: Delivery[] = [];
export const visualFile = (path: string) =>
  /\.(?:html?|md|markdown|pdf|drawio|png|jpe?g|gif|webp|svg|avif)$/i.test(path);
export const deliveryUrl = (thread: string) => `api/threads/${encodeURIComponent(thread)}/file-locations`;

export function shouldPresent(item: Delivery, mode: DeliveryMode) {
  if (mode === 'cards' || item.presentation === 'card' || item.kind === 'dock') return false;
  if (item.presentation === 'auto') return mode === 'smart' && visualFile(item.path);
  return true;
}

export function useDeliveries(
  device: string,
  thread: string | null,
  status: string | undefined,
  onLive: (item: Delivery, mode: DeliveryMode) => void
) {
  const [mode, setMode] = useState<DeliveryMode>(() => {
    try {
      const saved = localStorage.getItem(preference);
      if (saved === 'explicit' || saved === 'cards') return saved;
    } catch {
      return 'smart';
    }
    return 'smart';
  });
  const scope = JSON.stringify([device, thread]);
  const [items, setItems] = useScopedState<Delivery[]>(scope, empty);
  const live = useRef(onLive);
  live.current = onLive;
  const currentMode = useRef(mode);
  currentMode.current = mode;
  const refresh = useRef<(id?: string) => void>(() => {});
  const idle = status !== 'running';
  const wasBusy = useRef(false);
  useEffect(() => {
    if (!thread) return;
    let request: AbortController | null = null;
    let pending: string | undefined;
    let highest = 0;
    let unsupported = false;
    const read = (id?: string) => {
      if (unsupported && !id) return;
      if (id) pending = id;
      request?.abort();
      request = new AbortController();
      const { signal } = request;
      void deviceRequest<{ deliveries: Delivery[] }>(
        device,
        `${deliveryUrl(thread)}/deliveries`,
        { signal, cache: 'no-store' },
        thread
      )
        .then((result) => {
          if (signal.aborted || !Array.isArray(result?.deliveries)) return;
          const next = result.deliveries;
          setItems((previous) =>
            previous.length === next.length && previous.every((item, index) => item.id === next[index]?.id)
              ? previous
              : next
          );
          const head = next[0];
          if (head && head.id === pending && head.revision > highest) live.current(head, currentMode.current);
          highest = Math.max(highest, head?.revision ?? 0);
          pending = undefined;
        })
        .catch((cause) => {
          if (signal.aborted) return;
          pending = undefined;
          unsupported = cause instanceof ApiError && [404, 501].includes(cause.statusCode);
        });
    };
    refresh.current = read;
    wasBusy.current = false;
    read();
    const visible = () => {
      if (!document.hidden) read();
      else pending = undefined;
    };
    document.addEventListener('visibilitychange', visible);
    return () => {
      refresh.current = () => {};
      request?.abort();
      document.removeEventListener('visibilitychange', visible);
    };
  }, [device, thread, setItems]);
  useEffect(() => {
    if (idle && wasBusy.current) refresh.current();
    wasBusy.current = !idle;
  }, [scope, idle]);
  return {
    items,
    refresh,
    mode,
    changeMode(next: DeliveryMode) {
      setMode(next);
      try {
        localStorage.setItem(preference, next);
      } catch {
        return;
      }
    },
  };
}
