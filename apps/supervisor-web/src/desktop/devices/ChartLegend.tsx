import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from 'react';
import { ErrorMark, MiddleName } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';

const STORAGE_PREFIX = 'pockymoe.stats.chartHidden.';

function readSessionHidden(chartId: string): Set<string> {
  try {
    const raw = window.sessionStorage.getItem(`${STORAGE_PREFIX}${chartId}`);
    if (!raw) return new Set();
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((v): v is string => typeof v === 'string'));
  } catch {
    return new Set();
  }
}

function writeSessionHidden(chartId: string, hidden: ReadonlySet<string>): void {
  try {
    const key = `${STORAGE_PREFIX}${chartId}`;
    if (hidden.size === 0) window.sessionStorage.removeItem(key);
    else window.sessionStorage.setItem(key, JSON.stringify([...hidden]));
  } catch {
    /* Session storage may be unavailable in restricted contexts. */
  }
}

export interface ChartSeriesHandlers {
  onMouseEnter(): void;
  onMouseLeave(): void;
  onFocus(): void;
  onBlur(): void;
}

export interface ChartSeriesState {
  chartId: string;
  highlightedId: string | null;
  hiddenIds: ReadonlySet<string>;
  visibleIds: string[];
  hiddenCount: number;
  allHidden: boolean;
  isHidden(id: string): boolean;
  isHighlighted(id: string): boolean;
  isDimmed(id: string): boolean;
  setHighlighted(id: string | null): void;
  toggle(id: string): void;
  showAll(): void;
  seriesProps(id: string): ChartSeriesHandlers;
}

/**
 * Shared hover/focus highlight and session-persisted visibility toggle state
 * for every chart on the device statistics page.
 */
export function useChartSeriesState(chartId: string, itemIds: readonly string[]): ChartSeriesState {
  const [hiddenIds, setHiddenIds] = useState<Set<string>>(() => readSessionHidden(chartId));
  const [highlightedId, setHighlightedId] = useState<string | null>(null);
  const prevChartId = useRef(chartId);

  useEffect(() => {
    if (prevChartId.current !== chartId) {
      prevChartId.current = chartId;
      setHiddenIds(readSessionHidden(chartId));
      setHighlightedId(null);
    }
  }, [chartId]);

  const itemIdSet = useMemo(() => new Set(itemIds), [itemIds]);

  const activeHighlighted = highlightedId != null && itemIdSet.has(highlightedId) && !hiddenIds.has(highlightedId)
    ? highlightedId
    : null;

  const visibleIds = useMemo(() => itemIds.filter(id => !hiddenIds.has(id)), [itemIds, hiddenIds]);
  const hiddenCount = itemIds.length - visibleIds.length;
  const allHidden = itemIds.length > 0 && visibleIds.length === 0;

  const isHidden = useCallback((id: string) => hiddenIds.has(id), [hiddenIds]);
  const isHighlighted = useCallback(
    (id: string) => activeHighlighted === id && !hiddenIds.has(id),
    [activeHighlighted, hiddenIds],
  );
  const isDimmed = useCallback(
    (id: string) => activeHighlighted !== null && activeHighlighted !== id && !hiddenIds.has(id),
    [activeHighlighted, hiddenIds],
  );

  const toggle = useCallback((id: string) => {
    setHiddenIds(prev => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      writeSessionHidden(chartId, next);
      return next;
    });
    setHighlightedId(prev => (prev === id ? null : prev));
  }, [chartId]);

  const showAll = useCallback(() => {
    setHiddenIds(() => {
      const next = new Set<string>();
      writeSessionHidden(chartId, next);
      return next;
    });
    setHighlightedId(null);
  }, [chartId]);

  const seriesProps = useCallback((id: string): ChartSeriesHandlers => ({
    onMouseEnter: () => setHighlightedId(id),
    onMouseLeave: () => setHighlightedId(prev => (prev === id ? null : prev)),
    onFocus: () => setHighlightedId(id),
    onBlur: () => setHighlightedId(prev => (prev === id ? null : prev)),
  }), []);

  return useMemo<ChartSeriesState>(() => ({
    chartId,
    highlightedId: activeHighlighted,
    hiddenIds,
    visibleIds,
    hiddenCount,
    allHidden,
    isHidden,
    isHighlighted,
    isDimmed,
    setHighlighted: setHighlightedId,
    toggle,
    showAll,
    seriesProps,
  }), [
    chartId,
    activeHighlighted,
    hiddenIds,
    visibleIds,
    hiddenCount,
    allHidden,
    isHidden,
    isHighlighted,
    isDimmed,
    toggle,
    showAll,
    seriesProps,
  ]);
}

export interface ChartLegendItem {
  id: string;
  label: string;
  color: string;
  /** Optional short numeric value displayed alongside the series label (in text colour). */
  value?: string;
  /** Optional expanded detail text (e.g. members inside "Other") shown in tooltip and Info button. */
  detail?: string;
  /** Render an accessible touch-friendly Info button next to the legend item when `detail` is set. */
  showDetailInfo?: boolean;
  shape?: 'bar' | 'line' | 'dot' | 'cell';
  truncate?: boolean;
}

export function ChartLegend({
  items,
  state,
  ariaLabel,
  testId,
  className,
  trailing,
  compact = false,
}: {
  items: readonly ChartLegendItem[];
  state: ChartSeriesState;
  ariaLabel?: string;
  testId?: string;
  className?: string;
  trailing?: ReactNode;
  compact?: boolean;
}) {
  const { t } = useI18n();
  const groupRef = useRef<HTMLDivElement | null>(null);
  const [hoveredDetailId, setHoveredDetailId] = useState<string | null>(null);

  if (!items.length && !trailing) return null;

  const handleKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    const buttons = groupRef.current?.querySelectorAll<HTMLButtonElement>('button.pd-legend-item');
    if (!buttons || buttons.length === 0) return;
    event.preventDefault();
    const nextIndex = event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? buttons.length - 1
        : (index + (event.key === 'ArrowRight' ? 1 : buttons.length - 1)) % buttons.length;
    buttons[nextIndex]?.focus();
  };

  return (
    <div
      ref={groupRef}
      className={`pd-chart-legend${compact ? ' is-compact' : ''}${className ? ` ${className}` : ''}`}
      role="group"
      aria-label={ariaLabel ?? t('desktopDevices.chartLegend')}
      data-testid={testId}
    >
      {items.map((item, idx) => {
        const hidden = state.isHidden(item.id);
        const highlighted = state.isHighlighted(item.id);
        const dimmed = state.isDimmed(item.id);
        const showTip = Boolean(item.detail) && hoveredDetailId === item.id;
        return (
          <span key={item.id} className="pd-legend-slot">
            <button
              type="button"
              className="pd-legend-item"
              data-legend-id={item.id}
              data-shape={item.shape ?? 'bar'}
              data-highlighted={highlighted || undefined}
              data-dimmed={dimmed || undefined}
              data-hidden={hidden || undefined}
              aria-pressed={!hidden}
              title={item.detail ?? `${item.label} · ${t('desktopDevices.legendItemToggleHint')}`}
              onClick={() => state.toggle(item.id)}
              onMouseEnter={() => {
                if (!hidden) state.setHighlighted(item.id);
                if (item.detail) setHoveredDetailId(item.id);
              }}
              onMouseLeave={() => {
                state.setHighlighted(null);
                setHoveredDetailId(prev => (prev === item.id ? null : prev));
              }}
              onFocus={() => {
                if (!hidden) state.setHighlighted(item.id);
                if (item.detail) setHoveredDetailId(item.id);
              }}
              onBlur={() => {
                state.setHighlighted(null);
                setHoveredDetailId(prev => (prev === item.id ? null : prev));
              }}
              onKeyDown={event => handleKeyDown(event, idx)}
            >
              <i
                className="pd-legend-swatch"
                style={{ '--legend-color': item.color } as CSSProperties}
                aria-hidden="true"
              />
              <span className="pd-legend-label">
                {item.truncate ? <MiddleName name={item.label} /> : item.label}
              </span>
              {item.value ? <span className="pd-legend-val">{item.value}</span> : null}
            </button>
            {item.detail && item.showDetailInfo ? (
              <ErrorMark
                className="pd-info pd-legend-info"
                kind="unavailable"
                message={item.detail}
                label={item.label}
                announce={false}
              />
            ) : null}
            {showTip && item.detail ? (
              <span className="pd-legend-tip" role="tooltip">
                {item.detail}
              </span>
            ) : null}
          </span>
        );
      })}
      {state.hiddenCount > 0 ? (
        <button type="button" className="pd-legend-reset" onClick={state.showAll}>
          {t('desktopDevices.showAllSeries')}
        </button>
      ) : null}
      {trailing ? <span className="pd-legend-trailing">{trailing}</span> : null}
    </div>
  );
}
