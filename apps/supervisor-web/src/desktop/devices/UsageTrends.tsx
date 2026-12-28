import { useMemo, useState } from 'react';
import { Link } from 'react-router-dom';
import { MiddleName } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { ChartLegend, useChartSeriesState, type ChartLegendItem } from './ChartLegend';
import {
  cacheHitRate,
  compact,
  exact,
  FAMILY_ORDER,
  formatDeltaPoints,
  formatPercent,
  MAX_PALETTE_SLOTS,
  money,
  selectTopSeriesIds,
  turns,
  type SeriesEntry,
  type SeriesGranularity,
  type StatsRange,
  type StatsWindowSpec,
  type TurnOrigin,
} from './model';
import {
  coarsenBucketKey,
  familyLabel,
  mergeAccountActivity,
  mergeAccountBreakdowns,
  mergeAccountKpis,
  mergeAccountSeries,
  modelLabel,
  type MergedKpis,
  type MergedSeriesBucket,
  type ThreadTreeNode,
  type UsageMetric,
  type UsageSource,
} from './usage';
import {
  duplicateLocalBucketKeys,
  formatBucketFullLabel,
  formatBucketTick,
  selectVisibleTicks,
  shouldUseWeekdayHeatmap,
  spansMultipleLocalDates,
} from './windowing';
import { useUsageColors } from './UsageColors';
import { MODEL_PRICING_HREF } from './UsageEmpty';
import { Info } from './UsagePanel';
import type { DesktopIndex } from '../data/types';

type StackMode = 'model' | 'family' | 'thread' | 'device';
type CacheMode = 'family' | 'model';

/** Minimum bucket sample to treat a cache-hit rate point as steady-state rather than a low-sample probe. */
const CACHE_LOW_SAMPLE_MIN_TURNS = 2;
const CACHE_LOW_SAMPLE_MIN_INPUT = 5_000;
const MIN_CACHE_DELTA_INPUT = 5_000;

export function isLowSampleCachePoint(turnCount: number, inputTokens: number): boolean {
  return inputTokens > 0 && (turnCount < CACHE_LOW_SAMPLE_MIN_TURNS || inputTokens < CACHE_LOW_SAMPLE_MIN_INPUT);
}

interface StackSeriesDef {
  id: string;
  label: string;
  color: string;
  total: number;
  detail?: string;
}

interface CachePointDef {
  key: string;
  turns: number;
  inputTokens: number;
  cachedTokens: number;
  rate: number | null;
  lowSample: boolean;
}

interface CacheSeriesDef {
  id: string;
  label: string;
  color: string;
  totalTurns: number;
  totalInput: number;
  totalCached: number;
  prevInput: number;
  prevRate: number | null;
  detail?: string;
  points: CachePointDef[];
}

function entryMetric(entry: SeriesEntry | undefined, metric: UsageMetric): number {
  if (!entry) return 0;
  return metric === 'tokens' ? entry.tokens : (entry.costUsd ?? 0);
}

function formatMetricVal(value: number, metric: UsageMetric): string {
  return metric === 'tokens' ? compact(value) : money(value);
}

function formatOtherMembersDetail(
  members: Map<string, { label: string; total: number }>,
  formatVal: (v: number) => string,
  t: ReturnType<typeof useI18n>['t'],
): string | undefined {
  if (!members.size) return undefined;
  const sorted = [...members.values()].sort((a, b) => b.total - a.total || a.label.localeCompare(b.label));
  const shown = sorted.slice(0, 6).map(m => `${m.label} (${formatVal(m.total)})`);
  const extra = sorted.length - shown.length;
  const items = extra > 0
    ? `${shown.join(t('desktopDevices.listSeparator'))}${t('desktopDevices.listSeparator')}${t('desktopDevices.otherContainsMore', { count: extra })}`
    : shown.join(t('desktopDevices.listSeparator'));
  return t('desktopDevices.otherContains', { count: sorted.length, items });
}

function FleetUnavailableNotice({
  supportedCount,
  unsupported,
  allMessage,
}: {
  supportedCount: number;
  unsupported: string[];
  allMessage: string;
}) {
  const { t } = useI18n();
  if (supportedCount > 0 || !unsupported.length) return null;
  return (
    <div className="pd-fleet-notice" role="status">
      {`${allMessage} (${unsupported.join(t('desktopDevices.listSeparator'))})`}
    </div>
  );
}

function FleetPartialInfo({
  supportedCount,
  unsupported,
}: {
  supportedCount: number;
  unsupported: string[];
}) {
  const { t } = useI18n();
  if (supportedCount === 0 || !unsupported.length) return null;
  return (
    <Info
      message={t('desktopDevices.mixedFleetNotice', {
        updated: supportedCount,
        devices: unsupported.join(t('desktopDevices.listSeparator')),
      })}
    />
  );
}

/** Turns ran, but this chart has nothing to draw from them: say what is missing. */
function NoTrendData({ unpriced = false }: { unpriced?: boolean }) {
  const { t } = useI18n();
  return (
    <div className="pd-chart-empty">
      {unpriced
        ? <span>{t('desktopDevices.usageNoPrices')} <Link className="pd-link" to={MODEL_PRICING_HREF}>{t('desktopDevices.setPrices')}</Link></span>
        : t('desktopDevices.usageNoTokens')}
    </div>
  );
}

function StackedTrendPanel({
  buckets,
  granularity,
  timeZone,
  metric,
  unpriced,
  threads,
  deviceNames,
  supportedCount,
  unsupported,
}: {
  buckets: MergedSeriesBucket[];
  granularity: SeriesGranularity;
  timeZone: string;
  metric: UsageMetric;
  /** Costs are asked for and no model that ran has a price. */
  unpriced: boolean;
  threads: ThreadTreeNode[];
  deviceNames: Map<string, string>;
  supportedCount: number;
  unsupported: string[];
}) {
  const { t } = useI18n();
  const { modelColor, familyColor, deviceColor, threadColor } = useUsageColors();
  const [stackBy, setStackBy] = useState<StackMode>('model');
  const [asTable, setAsTable] = useState(false);
  const [selected, setSelected] = useState<number | null>(null);

  const { series, matrix, rawMaxTotal } = useMemo(() => {
    const bucketKeys = buckets.map(b => b.key);
    const seriesTotals = new Map<string, { label: string; color: string; total: number }>();
    const otherMembers = new Map<string, { label: string; total: number }>();
    const rawGrid: Map<string, number>[] = buckets.map(() => new Map());

    const addCell = (bucketIdx: number, id: string, label: string, color: string, val: number) => {
      if (val <= 0) return;
      const cell = rawGrid[bucketIdx]!;
      cell.set(id, (cell.get(id) ?? 0) + val);
      const cur = seriesTotals.get(id);
      if (cur) cur.total += val;
      else seriesTotals.set(id, { label, color, total: val });
    };

    const addOtherMember = (key: string, label: string, val: number) => {
      if (val <= 0) return;
      const cur = otherMembers.get(key);
      if (cur) cur.total += val;
      else otherMembers.set(key, { label, total: val });
    };

    if (stackBy === 'model') {
      const viewModelTotals = new Map<string, number>();
      for (const bucket of buckets) {
        for (const [modelId, entry] of bucket.byModel) {
          const val = entryMetric(entry, metric);
          if (val > 0) viewModelTotals.set(modelId, (viewModelTotals.get(modelId) ?? 0) + val);
        }
      }
      const keptModels = selectTopSeriesIds(viewModelTotals, MAX_PALETTE_SLOTS);
      buckets.forEach((bucket, idx) => {
        for (const [modelId, entry] of bucket.byModel) {
          const val = entryMetric(entry, metric);
          if (val <= 0) continue;
          const isOther = !keptModels.has(modelId);
          const id = isOther ? '__other__' : modelId;
          const label = isOther ? t('desktopDevices.otherCategory') : modelLabel(modelId);
          const color = isOther ? 'var(--usage-other)' : modelColor(modelId);
          if (isOther) addOtherMember(modelId, modelLabel(modelId), val);
          addCell(idx, id, label, color, val);
        }
      });
    } else if (stackBy === 'family') {
      buckets.forEach((bucket, idx) => {
        for (const fam of FAMILY_ORDER) {
          const val = entryMetric(bucket.byFamily.get(fam), metric);
          if (val > 0) addCell(idx, fam, familyLabel(fam), familyColor(fam), val);
        }
      });
    } else if (stackBy === 'device') {
      const viewDeviceTotals = new Map<string, number>();
      for (const bucket of buckets) {
        for (const [devId, entry] of bucket.byDevice) {
          const val = entryMetric(entry, metric);
          if (val > 0) viewDeviceTotals.set(devId, (viewDeviceTotals.get(devId) ?? 0) + val);
        }
      }
      const keptDevices = selectTopSeriesIds(viewDeviceTotals, MAX_PALETTE_SLOTS);
      buckets.forEach((bucket, idx) => {
        for (const [devId, entry] of bucket.byDevice) {
          const val = entryMetric(entry, metric);
          if (val <= 0) continue;
          const isOther = !keptDevices.has(devId);
          const id = isOther ? '__other__' : devId;
          const name = deviceNames.get(devId) ?? devId;
          const label = isOther ? t('desktopDevices.otherCategory') : name;
          const color = isOther ? 'var(--usage-other)' : deviceColor(devId);
          if (isOther) addOtherMember(devId, name, val);
          addCell(idx, id, label, color, val);
        }
      });
    } else {
      // Top 6 root threads by current-view metric + "Other" remainder.
      const realThreads = threads.filter(n => !n.isOthers && !n.deleted);
      const sortedThreads = [...realThreads].sort(
        (a, b) => (metric === 'tokens' ? b.total.tokens - a.total.tokens : (b.total.costUsd ?? 0) - (a.total.costUsd ?? 0)) || a.title.localeCompare(b.title),
      );
      const top6 = sortedThreads.slice(0, 6);
      for (const extraThread of sortedThreads.slice(6)) {
        const tv = metric === 'tokens' ? extraThread.total.tokens : (extraThread.total.costUsd ?? 0);
        if (tv > 0) addOtherMember(extraThread.key, extraThread.title, tv);
      }
      for (const special of threads.filter(n => n.isOthers || n.deleted)) {
        const tv = metric === 'tokens' ? special.total.tokens : (special.total.costUsd ?? 0);
        if (tv > 0) addOtherMember(special.key, special.title, tv);
      }
      const bucketIndexByKey = new Map(bucketKeys.map((k, i) => [k, i]));
      const topSumPerBucket = buckets.map(() => 0);

      for (const node of top6) {
        const color = threadColor(node.key);
        for (const pt of node.series) {
          const targetKey = bucketIndexByKey.has(pt.key)
            ? pt.key
            : coarsenBucketKey(pt.key, pt.key.length === 2 ? 'hour' : pt.key.includes('T') ? 'hour' : 'day', granularity, timeZone);
          const idx = bucketIndexByKey.get(targetKey);
          if (idx == null) continue;
          const val = metric === 'tokens' ? pt.tokens : (pt.costUsd ?? 0);
          if (val > 0) {
            addCell(idx, node.key, node.title, color, val);
            topSumPerBucket[idx] = (topSumPerBucket[idx] ?? 0) + val;
          }
        }
      }
      buckets.forEach((bucket, idx) => {
        const total = entryMetric(bucket, metric);
        const remainder = Math.max(0, total - (topSumPerBucket[idx] ?? 0));
        if (remainder > 0.0001) {
          addCell(idx, '__other__', t('desktopDevices.otherCategory'), 'var(--usage-other)', remainder);
        }
      });
    }

    const otherDetail = formatOtherMembersDetail(otherMembers, v => formatMetricVal(v, metric), t);

    let ordered: StackSeriesDef[];
    if (stackBy === 'family') {
      ordered = FAMILY_ORDER
        .filter(f => seriesTotals.has(f))
        .map(f => ({ id: f, ...seriesTotals.get(f)! }));
    } else {
      ordered = [...seriesTotals.entries()]
        .map(([id, v]) => ({ id, ...v, ...(id === '__other__' && otherDetail ? { detail: otherDetail } : {}) }))
        .sort((a, b) => {
          if (a.id === '__other__') return 1;
          if (b.id === '__other__') return -1;
          return b.total - a.total || a.label.localeCompare(b.label);
        });
    }

    const totals = rawGrid.map(cell => [...cell.values()].reduce((s, v) => s + v, 0));
    const max = Math.max(0, ...totals);
    return { series: ordered, matrix: rawGrid, rawMaxTotal: max };
  }, [buckets, stackBy, metric, threads, deviceNames, granularity, timeZone, modelColor, familyColor, deviceColor, threadColor, t]);

  const seriesIds = useMemo(() => series.map(s => s.id), [series]);
  const seriesState = useChartSeriesState(`trend-stacked-${stackBy}`, seriesIds);

  const visibleSeries = useMemo(
    () => series.filter(s => !seriesState.isHidden(s.id)),
    [series, seriesState],
  );
  const bucketTotals = useMemo(
    () => matrix.map(cell => visibleSeries.reduce((sum, s) => sum + (cell.get(s.id) ?? 0), 0)),
    [matrix, visibleSeries],
  );
  const maxTotal = useMemo(() => Math.max(0, ...bucketTotals), [bucketTotals]);

  const titleKey = granularity === '5m'
    ? metric === 'tokens' ? 'desktopDevices.trend5mTokens' : 'desktopDevices.trend5mCost'
    : granularity === 'hour'
      ? metric === 'tokens' ? 'desktopDevices.trendHourlyTokens' : 'desktopDevices.trendHourlyCost'
      : granularity === '6h'
        ? metric === 'tokens' ? 'desktopDevices.trend6hTokens' : 'desktopDevices.trend6hCost'
        : granularity === 'week'
          ? metric === 'tokens' ? 'desktopDevices.trendWeeklyTokens' : 'desktopDevices.trendWeeklyCost'
          : granularity === 'month'
            ? metric === 'tokens' ? 'desktopDevices.trendMonthlyTokens' : 'desktopDevices.trendMonthlyCost'
            : metric === 'tokens' ? 'desktopDevices.trendDailyTokens' : 'desktopDevices.trendDailyCost';

  const stackLabel = stackBy === 'model'
    ? t('desktopDevices.model')
    : stackBy === 'family'
      ? t('desktopDevices.groupFamily')
      : stackBy === 'thread'
        ? t('desktopDevices.groupThread')
        : t('desktopDevices.device');

  const width = 620;
  const height = 212;
  const left = 60;
  const right = 18;
  const top = 22;
  const baseline = 180;
  const plotH = baseline - top;
  const plotW = width - left - right;
  const step = plotW / Math.max(1, buckets.length);
  const barWidth = Math.max(4, Math.min(34, step * 0.56));
  const segGap = 2;
  const scale = Math.max(maxTotal, Number.EPSILON);
  const showBarTotals = buckets.length <= 12;
  const hasPartial = buckets.some(b => Boolean(b.partial));
  const multiDay = useMemo(() => spansMultipleLocalDates(buckets, timeZone), [buckets, timeZone]);
  const dupes = useMemo(() => duplicateLocalBucketKeys(buckets, timeZone), [buckets, timeZone]);
  const visibleTicks = useMemo(() => selectVisibleTicks(buckets, granularity, timeZone, plotW), [buckets, granularity, timeZone, plotW]);
  const fullLabel = (b: MergedSeriesBucket) => formatBucketFullLabel(b, granularity, timeZone, t, { multiDay, duplicates: dupes });

  const activeIdx = selected != null && selected < buckets.length ? selected : null;

  const legendItems: ChartLegendItem[] = useMemo(
    () => series.map(s => ({
      id: s.id,
      label: s.label,
      color: s.color,
      ...(s.detail ? { detail: s.detail, showDetailInfo: true } : {}),
      shape: 'bar',
      truncate: stackBy === 'model' || stackBy === 'thread',
    })),
    [series, stackBy],
  );

  return (
    <section className="pd-chart-panel pd-trend-panel" data-testid="trend-stacked-panel">
      <header className="pd-trend-panel-head">
        <div className="pd-trend-panel-title">
          <h3>{t(titleKey)}</h3>
          <FleetPartialInfo supportedCount={supportedCount} unsupported={unsupported} />
          <span className="pd-trend-panel-sub">{t('desktopDevices.stackedBy', { by: stackLabel })}</span>
        </div>
        <div className="pd-trend-panel-actions">
          <div className="pd-segment" role="group" aria-label={t('desktopDevices.stackBy')}>
            {(['model', 'family', 'thread', 'device'] as const).map(opt => (
              <button
                key={opt}
                type="button"
                aria-pressed={stackBy === opt}
                onClick={() => { setStackBy(opt); setSelected(null); }}
              >
                {t(
                  opt === 'model'
                    ? 'desktopDevices.model'
                    : opt === 'family'
                      ? 'desktopDevices.groupFamily'
                      : opt === 'thread'
                        ? 'desktopDevices.groupThread'
                        : 'desktopDevices.device',
                )}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="pd-table-toggle"
            aria-pressed={asTable}
            onClick={() => setAsTable(v => !v)}
          >
            {t('desktopDevices.viewAsTable')}
          </button>
        </div>
      </header>

      <FleetUnavailableNotice supportedCount={supportedCount} unsupported={unsupported} allMessage={t('desktopDevices.dimensionAllNeedUpdate')} />

      {supportedCount === 0 ? null : !buckets.length || rawMaxTotal <= 0 ? (
        <NoTrendData unpriced={unpriced} />
      ) : asTable ? (
        <div className="pd-chart-data-table-wrap">
          <table className="pd-chart-data-table">
            <thead>
              <tr>
                <th scope="col">{t('desktopDevices.byTimeBucket')}</th>
                {visibleSeries.map(s => (
                  <th key={s.id} scope="col">{s.label}</th>
                ))}
                <th scope="col">{t('desktopDevices.total')}</th>
              </tr>
            </thead>
            <tbody>
              {buckets.map((bucket, idx) => (
                <tr key={bucket.key}>
                  <th scope="row">{fullLabel(bucket)}</th>
                  {visibleSeries.map(s => {
                    const val = matrix[idx]?.get(s.id) ?? 0;
                    return <td key={s.id}>{val > 0 ? formatMetricVal(val, metric) : '—'}</td>;
                  })}
                  <td>{bucketTotals[idx]! > 0 ? formatMetricVal(bucketTotals[idx]!, metric) : '—'}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="pd-chart-wrap">
          {seriesState.allHidden ? (
            <div className="pd-chart-empty">{t('desktopDevices.allSeriesHidden')}</div>
          ) : (
            <svg
              viewBox={`0 0 ${width} ${height}`}
              role="group"
              aria-label={`${t(titleKey)} · ${t('desktopDevices.stackedBy', { by: stackLabel })}`}
              onMouseLeave={() => { setSelected(null); seriesState.setHighlighted(null); }}
            >
              {[0, 0.5, 1].map(frac => {
                const y = baseline - frac * plotH;
                const label = frac === 0 ? '0' : formatMetricVal(maxTotal * frac, metric);
                return (
                  <g key={frac}>
                    <line x1={left} x2={width - right} y1={y} y2={y} className={frac === 0 ? 'pd-axis' : 'pd-grid-line'} />
                    <text x={left - 8} y={y + 3} textAnchor="end" className="pd-axis-label">{label}</text>
                  </g>
                );
              })}
              {buckets.map((bucket, idx) => {
                const cell = matrix[idx]!;
                const nonZero = visibleSeries
                  .map(s => ({ s, val: cell.get(s.id) ?? 0 }))
                  .filter(item => item.val > 0);
                const total = bucketTotals[idx] ?? 0;
                const totalH = (total / scale) * plotH;
                const availGap = Math.max(0, nonZero.length - 1) * segGap;
                const usableH = Math.max(0, totalH - availGap);
                const x = left + idx * step + (step - barWidth) / 2;
                let yCursor = baseline;
                const isPartial = Boolean(bucket.partial);
                const isLastNow = idx === buckets.length - 1 && isPartial;
                const desc = nonZero.length
                  ? nonZero.map(item => `${item.s.label} ${formatMetricVal(item.val, metric)}`).join(t('desktopDevices.listSeparator'))
                  : formatMetricVal(0, metric);
                const topY = nonZero.length ? Math.max(top, baseline - totalH) : baseline - 4;
                const outlineH = Math.max(4, baseline - topY);

                return (
                  <g
                    key={bucket.key}
                    tabIndex={0}
                    data-partial-bucket={isPartial ? 'true' : undefined}
                    aria-label={t('desktopDevices.chartValue', { period: fullLabel(bucket), values: desc })}
                    onMouseEnter={() => setSelected(idx)}
                    onFocus={() => setSelected(idx)}
                    onBlur={() => setSelected(prev => (prev === idx ? null : prev))}
                    onClick={() => setSelected(prev => (prev === idx ? null : idx))}
                    onKeyDown={event => {
                      if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
                      event.preventDefault();
                      const next = event.key === 'ArrowRight' ? Math.min(buckets.length - 1, idx + 1) : Math.max(0, idx - 1);
                      setSelected(next);
                      const target = event.currentTarget.parentElement?.querySelectorAll('g[tabindex]')[next] as SVGElement | undefined;
                      target?.focus();
                    }}
                  >
                    <rect
                      x={left + idx * step}
                      y={top - 6}
                      width={step}
                      height={plotH + 10}
                      rx={3}
                      fill={activeIdx === idx ? 'var(--theme-hover)' : 'transparent'}
                    />
                    {nonZero.map((item, segIdx) => {
                      const segH = total > 0 ? Math.max(1.5, (item.val / total) * usableH) : 0;
                      const segY = yCursor - segH;
                      yCursor = segY - (segIdx < nonZero.length - 1 ? segGap : 0);
                      const highlighted = seriesState.isHighlighted(item.s.id);
                      const dimmed = seriesState.isDimmed(item.s.id);
                      return (
                        <rect
                          key={item.s.id}
                          data-trend-segment={item.s.id}
                          data-highlighted={highlighted || undefined}
                          data-dimmed={dimmed || undefined}
                          x={x}
                          y={Math.max(top, segY)}
                          width={barWidth}
                          height={Math.max(1, segH)}
                          rx={Math.min(1.5, segH / 2)}
                          fill={item.s.color}
                          fillOpacity={dimmed ? 0.2 : isPartial ? 0.72 : 1}
                          stroke={highlighted ? 'var(--theme-fg)' : undefined}
                          strokeWidth={highlighted ? 1.4 : undefined}
                          onMouseEnter={() => seriesState.setHighlighted(item.s.id)}
                          onMouseLeave={() => seriesState.setHighlighted(null)}
                        />
                      );
                    })}
                    {isPartial ? (
                      <rect
                        className="pd-partial-bar-outline"
                        x={x - 0.5}
                        y={topY - 0.5}
                        width={barWidth + 1}
                        height={outlineH + 1}
                        rx={2}
                        fill="none"
                        stroke="var(--theme-fg-muted)"
                        strokeWidth={1}
                        strokeDasharray="2 2"
                      />
                    ) : null}
                    {showBarTotals && total > 0 ? (
                      <text
                        x={left + (idx + 0.5) * step}
                        y={Math.max(12, baseline - totalH - 5)}
                        textAnchor="middle"
                        className="pd-bar-total-label"
                      >
                        {formatMetricVal(total, metric)}
                      </text>
                    ) : null}
                    {visibleTicks.has(idx) ? (
                      <text
                        x={left + (idx + 0.5) * step}
                        y={height - 8}
                        textAnchor={idx === buckets.length - 1 ? 'end' : idx === 0 ? 'start' : 'middle'}
                        className={`pd-axis-label${isLastNow ? ' is-now' : ''}`}
                      >
                        {formatBucketTick(bucket, idx, buckets, granularity, timeZone, t)}
                      </text>
                    ) : null}
                  </g>
                );
              })}
            </svg>
          )}

          <div className="pd-chart-readout" role="status" aria-live="polite" data-testid="trend-stacked-readout">
            {activeIdx !== null ? (() => {
              const bucket = buckets[activeIdx]!;
              const cell = matrix[activeIdx]!;
              const rows = visibleSeries.map(s => ({ s, val: cell.get(s.id) ?? 0 })).filter(item => item.val > 0);
              return (
                <>
                  <strong>{fullLabel(bucket)}</strong>
                  <span className="pd-readout-total">{formatMetricVal(bucketTotals[activeIdx] ?? 0, metric)}</span>
                  {rows.length ? rows.map(item => (
                    <span
                      key={item.s.id}
                      className="pd-readout-item"
                      data-highlighted={seriesState.isHighlighted(item.s.id) || undefined}
                      data-dimmed={seriesState.isDimmed(item.s.id) || undefined}
                    >
                      <i style={{ background: item.s.color }} />
                      <span>{item.s.label}</span>
                      <b>{formatMetricVal(item.val, metric)}</b>
                    </span>
                  )) : <span>{formatMetricVal(0, metric)}</span>}
                </>
              );
            })() : (
              <span className="pd-readout-placeholder">
                {t('desktopDevices.total')}: <b>{formatMetricVal(bucketTotals.reduce((a, b) => a + b, 0), metric)}</b>
              </span>
            )}
          </div>

          <ChartLegend
            items={legendItems}
            state={seriesState}
            ariaLabel={`${t(titleKey)} · ${t('desktopDevices.chartLegend')}`}
            testId="trend-stacked-legend"
            trailing={hasPartial ? <span className="pd-partial-hint">{t('desktopDevices.partialBucketHint')}</span> : null}
          />
        </div>
      )}
    </section>
  );
}

function CacheHitRatePanel({
  buckets,
  granularity,
  timeZone,
  range,
  kpis,
  supportedCount,
  unsupported,
}: {
  buckets: MergedSeriesBucket[];
  granularity: SeriesGranularity;
  timeZone: string;
  range: StatsRange;
  kpis: MergedKpis;
  supportedCount: number;
  unsupported: string[];
}) {
  const { t } = useI18n();
  const { familyColor, modelColor } = useUsageColors();
  const [cacheBy, setCacheBy] = useState<CacheMode>('family');
  const [asTable, setAsTable] = useState(false);
  const [selectedBucket, setSelectedBucket] = useState<number | null>(null);

  const series = useMemo<CacheSeriesDef[]>(() => {
    if (cacheBy === 'family') {
      const out: CacheSeriesDef[] = [];
      for (const fam of FAMILY_ORDER) {
        let totalTurns = 0;
        let totalInput = 0;
        let totalCached = 0;
        const points: CachePointDef[] = buckets.map(bucket => {
          const entry = bucket.byFamily.get(fam);
          const ptTurns = entry?.turns ?? 0;
          const inputTokens = entry?.inputTokens ?? 0;
          const cachedTokens = entry?.cachedTokens ?? 0;
          totalTurns += ptTurns;
          totalInput += inputTokens;
          totalCached += cachedTokens;
          return {
            key: bucket.key,
            turns: ptTurns,
            inputTokens,
            cachedTokens,
            rate: cacheHitRate(cachedTokens, inputTokens),
            lowSample: isLowSampleCachePoint(ptTurns, inputTokens),
          };
        });
        if (totalInput <= 0) continue;
        const prev = kpis.previous.byFamily.get(fam);
        const prevInput = prev?.inputTokens ?? 0;
        const prevRate = prev ? cacheHitRate(prev.cachedTokens, prev.inputTokens) : null;
        out.push({
          id: fam,
          label: familyLabel(fam),
          color: familyColor(fam),
          totalTurns,
          totalInput,
          totalCached,
          prevInput,
          prevRate,
          points,
        });
      }
      return out;
    }

    // By model: pick the top N models by current-view input tokens and fold the rest into "__other__".
    const viewInputTotals = new Map<string, number>();
    for (const bucket of buckets) {
      for (const [modelId, entry] of bucket.byModel) {
        if (entry.inputTokens > 0) {
          viewInputTotals.set(modelId, (viewInputTotals.get(modelId) ?? 0) + entry.inputTokens);
        }
      }
    }
    const keptModels = selectTopSeriesIds(viewInputTotals, MAX_PALETTE_SLOTS);

    const modelBuckets = new Map<string, {
      label: string;
      color: string;
      totalTurns: number;
      totalInput: number;
      totalCached: number;
      byBucket: Map<string, { turns: number; input: number; cached: number }>;
      prevInput: number;
      prevCached: number;
    }>();
    const otherMembers = new Map<string, { label: string; total: number }>();

    const slotOf = (modelId: string) => {
      const isOther = !keptModels.has(modelId);
      return {
        id: isOther ? '__other__' : modelId,
        label: isOther ? t('desktopDevices.otherCategory') : modelLabel(modelId),
        color: isOther ? 'var(--usage-other)' : modelColor(modelId),
        isOther,
      };
    };

    for (const bucket of buckets) {
      for (const [modelId, entry] of bucket.byModel) {
        if (entry.inputTokens <= 0) continue;
        const slot = slotOf(modelId);
        if (slot.isOther) {
          const cur = otherMembers.get(modelId);
          if (cur) cur.total += entry.inputTokens;
          else otherMembers.set(modelId, { label: modelLabel(modelId), total: entry.inputTokens });
        }
        let target = modelBuckets.get(slot.id);
        if (!target) {
          target = { label: slot.label, color: slot.color, totalTurns: 0, totalInput: 0, totalCached: 0, byBucket: new Map(), prevInput: 0, prevCached: 0 };
          modelBuckets.set(slot.id, target);
        }
        target.totalTurns += entry.turns;
        target.totalInput += entry.inputTokens;
        target.totalCached += entry.cachedTokens;
        const cell = target.byBucket.get(bucket.key) ?? { turns: 0, input: 0, cached: 0 };
        cell.turns += entry.turns;
        cell.input += entry.inputTokens;
        cell.cached += entry.cachedTokens;
        target.byBucket.set(bucket.key, cell);
      }
    }
    for (const [modelId, prev] of kpis.previous.byModel) {
      const slot = slotOf(modelId);
      const target = modelBuckets.get(slot.id);
      if (target) {
        target.prevInput += prev.inputTokens;
        target.prevCached += prev.cachedTokens;
      }
    }

    const otherDetail = formatOtherMembersDetail(otherMembers, v => compact(v), t);

    return [...modelBuckets.entries()]
      .sort((a, b) => {
        if (a[0] === '__other__') return 1;
        if (b[0] === '__other__') return -1;
        return b[1].totalInput - a[1].totalInput || a[1].label.localeCompare(b[1].label);
      })
      .map(([id, m]) => ({
        id,
        label: m.label,
        color: m.color,
        totalTurns: m.totalTurns,
        totalInput: m.totalInput,
        totalCached: m.totalCached,
        prevInput: m.prevInput,
        prevRate: cacheHitRate(m.prevCached, m.prevInput),
        ...(id === '__other__' && otherDetail ? { detail: otherDetail } : {}),
        points: buckets.map(bucket => {
          const cell = m.byBucket.get(bucket.key);
          const ptTurns = cell?.turns ?? 0;
          const inputTokens = cell?.input ?? 0;
          const cachedTokens = cell?.cached ?? 0;
          return {
            key: bucket.key,
            turns: ptTurns,
            inputTokens,
            cachedTokens,
            rate: cacheHitRate(cachedTokens, inputTokens),
            lowSample: isLowSampleCachePoint(ptTurns, inputTokens),
          };
        }),
      }));
  }, [buckets, cacheBy, kpis.previous, familyColor, modelColor, t]);

  const seriesIds = useMemo(() => series.map(s => s.id), [series]);
  const seriesState = useChartSeriesState(`cache-hit-${cacheBy}`, seriesIds);
  const visibleSeries = useMemo(() => series.filter(s => !seriesState.isHidden(s.id)), [series, seriesState]);

  const width = 660;
  const height = 224;
  const left = 44;
  const rightPad = 16;
  const top = 16;
  const baseline = 190;
  const plotW = width - left - rightPad;
  const plotH = baseline - top;
  const xFor = (idx: number) => (buckets.length <= 1 ? left + plotW / 2 : left + (idx / (buckets.length - 1)) * plotW);
  const yFor = (rate: number) => baseline - Math.max(0, Math.min(1, rate)) * plotH;
  const multiDay = useMemo(() => spansMultipleLocalDates(buckets, timeZone), [buckets, timeZone]);
  const dupes = useMemo(() => duplicateLocalBucketKeys(buckets, timeZone), [buckets, timeZone]);
  const visibleTicks = useMemo(() => selectVisibleTicks(buckets, granularity, timeZone, plotW), [buckets, granularity, timeZone, plotW]);
  const fullLabel = (b: MergedSeriesBucket) => formatBucketFullLabel(b, granularity, timeZone, t, { multiDay, duplicates: dupes });

  // Build non-bridging SVG path segments across zero-input gaps; mark partial & low-sample connectors dashed.
  const chartGeometry = useMemo(() => {
    let anyLowSample = false;
    const lines = visibleSeries.map(s => {
      interface PlotPt { x: number; y: number; idx: number; rate: number; partial: boolean; lowSample: boolean }
      const runs: PlotPt[][] = [];
      let current: PlotPt[] = [];
      s.points.forEach((pt, idx) => {
        if (pt.rate == null) {
          if (current.length) {
            runs.push(current);
            current = [];
          }
        } else {
          if (pt.lowSample) anyLowSample = true;
          current.push({
            x: xFor(idx),
            y: yFor(pt.rate),
            idx,
            rate: pt.rate,
            partial: Boolean(buckets[idx]?.partial),
            lowSample: pt.lowSample,
          });
        }
      });
      if (current.length) runs.push(current);

      const pathSegments: { d: string; dashed: boolean; faint: boolean }[] = [];
      for (const run of runs) {
        if (run.length < 2) continue;
        // Track the last segment within THIS run only so disconnected runs never bridge across zero-input gaps.
        let runPrev: { d: string; dashed: boolean; faint: boolean } | null = null;
        for (let i = 0; i < run.length - 1; i++) {
          const a = run[i]!;
          const b = run[i + 1]!;
          const isPartialSeg = b.partial && !a.partial;
          const isLowSeg = a.lowSample || b.lowSample;
          const dashed = isPartialSeg || isLowSeg;
          const faint = isLowSeg;
          if (runPrev && runPrev.dashed === dashed && runPrev.faint === faint) {
            runPrev.d += ` L${b.x.toFixed(1)},${b.y.toFixed(1)}`;
          } else {
            runPrev = {
              d: `M${a.x.toFixed(1)},${a.y.toFixed(1)} L${b.x.toFixed(1)},${b.y.toFixed(1)}`,
              dashed,
              faint,
            };
            pathSegments.push(runPrev);
          }
        }
      }
      return { series: s, runs, pathSegments };
    });

    return { lines, anyLowSample };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visibleSeries, buckets.length]);

  const activeIdx = selectedBucket != null && selectedBucket < buckets.length ? selectedBucket : null;
  const hitStep = buckets.length > 1 ? plotW / (buckets.length - 1) : plotW;

  const legendItems: ChartLegendItem[] = useMemo(
    () => series.map(s => {
      const wholeRate = cacheHitRate(s.totalCached, s.totalInput);
      return {
        id: s.id,
        label: s.label,
        color: s.color,
        value: formatPercent(wholeRate, 0),
        ...(s.detail ? { detail: s.detail, showDetailInfo: true } : {}),
        shape: 'line',
        truncate: cacheBy === 'model',
      };
    }),
    [series, cacheBy],
  );

  return (
    <section className="pd-chart-panel pd-cache-panel" data-testid="cache-hit-panel">
      <header className="pd-trend-panel-head">
        <div className="pd-trend-panel-title">
          <h3>{t('desktopDevices.cacheHitTrend')}</h3>
          <FleetPartialInfo supportedCount={supportedCount} unsupported={unsupported} />
          <span className="pd-trend-panel-sub">{t('desktopDevices.cacheHitFormula')}</span>
        </div>
        <div className="pd-trend-panel-actions">
          <div className="pd-segment" role="group" aria-label={t('desktopDevices.groupBy')}>
            <button type="button" aria-pressed={cacheBy === 'family'} onClick={() => setCacheBy('family')}>
              {t('desktopDevices.groupFamily')}
            </button>
            <button type="button" aria-pressed={cacheBy === 'model'} onClick={() => setCacheBy('model')}>
              {t('desktopDevices.model')}
            </button>
          </div>
          <button
            type="button"
            className="pd-table-toggle"
            aria-pressed={asTable}
            onClick={() => setAsTable(v => !v)}
          >
            {t('desktopDevices.viewAsTable')}
          </button>
        </div>
      </header>

      <FleetUnavailableNotice supportedCount={supportedCount} unsupported={unsupported} allMessage={t('desktopDevices.dimensionAllNeedUpdate')} />

      {supportedCount === 0 ? null : !series.length ? (
        <NoTrendData />
      ) : asTable ? (
        <div className="pd-chart-data-table-wrap">
          <table className="pd-chart-data-table">
            <thead>
              <tr>
                <th scope="col">{t('desktopDevices.byTimeBucket')}</th>
                {visibleSeries.map(s => (
                  <th key={s.id} scope="col">{s.label}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {buckets.map((bucket, idx) => (
                <tr key={bucket.key}>
                  <th scope="row">{fullLabel(bucket)}</th>
                  {visibleSeries.map(s => {
                    const pt = s.points[idx]!;
                    return (
                      <td key={s.id}>
                        {pt.rate != null ? `${formatPercent(pt.rate)} (${turns(pt.turns)} · ${compact(pt.cachedTokens)}/${compact(pt.inputTokens)})` : '—'}
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="pd-cache-grid">
          <div className="pd-cache-chart-col">
            {seriesState.allHidden ? (
              <div className="pd-chart-empty">{t('desktopDevices.allSeriesHidden')}</div>
            ) : (
              <svg
                className="pd-cache-svg"
                viewBox={`0 0 ${width} ${height}`}
                role="group"
                aria-label={t('desktopDevices.cacheHitTrend')}
                onMouseLeave={() => { setSelectedBucket(null); seriesState.setHighlighted(null); }}
              >
                {[0, 0.25, 0.5, 0.75, 1].map(frac => {
                  const y = yFor(frac);
                  return (
                    <g key={frac}>
                      <line x1={left} x2={width - rightPad} y1={y} y2={y} className={frac === 0 ? 'pd-axis' : 'pd-grid-line'} />
                      <text x={left - 8} y={y + 3} textAnchor="end" className="pd-axis-label">{`${Math.round(frac * 100)}%`}</text>
                    </g>
                  );
                })}

                {activeIdx !== null ? (
                  <line
                    x1={xFor(activeIdx)}
                    x2={xFor(activeIdx)}
                    y1={top}
                    y2={baseline}
                    className="pd-crosshair"
                    data-testid="cache-crosshair"
                  />
                ) : null}

                {/* Bucket hover/focus targets underneath series marks so direct series hover also works */}
                {buckets.map((bucket, idx) => {
                  const cx = xFor(idx);
                  const hitX = Math.max(left, cx - hitStep / 2);
                  const hitW = Math.min(width - rightPad - hitX, idx === 0 || idx === buckets.length - 1 ? hitStep / 2 + 6 : hitStep);
                  const summaryText = visibleSeries
                    .map(s => {
                      const pt = s.points[idx]!;
                      return pt.rate != null
                        ? `${s.label} ${formatPercent(pt.rate)} (${turns(pt.turns)})`
                        : `${s.label} ${t('desktopDevices.noInput')}`;
                    })
                    .join(t('desktopDevices.listSeparator'));
                  return (
                    <g key={bucket.key}>
                      {visibleTicks.has(idx) ? (
                        <text
                          x={cx}
                          y={height - 10}
                          textAnchor={idx === buckets.length - 1 ? 'end' : idx === 0 ? 'start' : 'middle'}
                          className={`pd-axis-label${idx === buckets.length - 1 && bucket.partial ? ' is-now' : ''}`}
                        >
                          {formatBucketTick(bucket, idx, buckets, granularity, timeZone, t)}
                        </text>
                      ) : null}
                      <rect
                        x={hitX}
                        y={top}
                        width={Math.max(8, hitW)}
                        height={plotH}
                        fill="transparent"
                        tabIndex={0}
                        role="button"
                        aria-label={t('desktopDevices.chartValue', { period: fullLabel(bucket), values: summaryText })}
                        onMouseEnter={() => setSelectedBucket(idx)}
                        onFocus={() => setSelectedBucket(idx)}
                        onBlur={() => setSelectedBucket(prev => (prev === idx ? null : prev))}
                        onClick={() => setSelectedBucket(prev => (prev === idx ? null : idx))}
                        onKeyDown={event => {
                          if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
                          event.preventDefault();
                          const next = event.key === 'ArrowRight' ? Math.min(buckets.length - 1, idx + 1) : Math.max(0, idx - 1);
                          setSelectedBucket(next);
                          const targets = event.currentTarget.ownerSVGElement?.querySelectorAll('rect[role="button"]');
                          (targets?.[next] as SVGElement | undefined)?.focus();
                        }}
                      />
                    </g>
                  );
                })}

                {/* Series lines (segmented at zero-input gaps) & point markers */}
                {chartGeometry.lines.map(({ series: s, runs, pathSegments }) => {
                  const highlighted = seriesState.isHighlighted(s.id);
                  const dimmed = seriesState.isDimmed(s.id);
                  const opacity = dimmed ? 0.18 : 1;
                  const solidRunCount = runs.filter(r => r.length >= 2).length;
                  return (
                    <g
                      key={s.id}
                      data-cache-series={s.id}
                      data-segment-count={solidRunCount}
                      data-highlighted={highlighted || undefined}
                      data-dimmed={dimmed || undefined}
                      opacity={opacity}
                      onMouseEnter={() => seriesState.setHighlighted(s.id)}
                      onMouseLeave={() => seriesState.setHighlighted(null)}
                    >
                      {pathSegments.map((seg, segIdx) => (
                        <path
                          key={segIdx}
                          d={seg.d}
                          fill="none"
                          stroke={s.color}
                          strokeWidth={highlighted ? 3 : 2}
                          strokeOpacity={seg.faint && !highlighted ? 0.65 : 1}
                          strokeDasharray={seg.dashed ? '4 3' : undefined}
                          strokeLinecap="round"
                          strokeLinejoin="round"
                        />
                      ))}
                      {runs.flat().map(pt => {
                        const hollow = pt.partial || pt.lowSample;
                        return (
                          <circle
                            key={pt.idx}
                            data-cache-point={`${s.id}:${pt.idx}`}
                            data-low-sample={pt.lowSample ? 'true' : undefined}
                            data-partial={pt.partial ? 'true' : undefined}
                            cx={pt.x}
                            cy={pt.y}
                            r={activeIdx === pt.idx ? 4.8 : highlighted ? 3.8 : hollow ? 3.2 : 2.8}
                            fill={hollow ? 'var(--theme-bg)' : s.color}
                            stroke={hollow ? s.color : 'var(--theme-bg)'}
                            strokeWidth={hollow ? (highlighted ? 2.2 : 1.8) : 1.2}
                            onMouseEnter={() => {
                              setSelectedBucket(pt.idx);
                              seriesState.setHighlighted(s.id);
                            }}
                          />
                        );
                      })}
                    </g>
                  );
                })}
              </svg>
            )}

            <div className="pd-chart-readout" role="status" aria-live="polite" data-testid="cache-hit-readout">
              {activeIdx !== null ? (
                <>
                  <strong>{fullLabel(buckets[activeIdx]!)}</strong>
                  {visibleSeries.map(s => {
                    const pt = s.points[activeIdx]!;
                    return (
                      <span
                        key={s.id}
                        className="pd-readout-item"
                        data-highlighted={seriesState.isHighlighted(s.id) || undefined}
                        data-dimmed={seriesState.isDimmed(s.id) || undefined}
                      >
                        <i style={{ background: s.color }} />
                        <span>{s.label}</span>
                        {pt.rate != null ? (
                          <b>
                            {formatPercent(pt.rate)}{' '}
                            <small>
                              ({turns(pt.turns)} · {compact(pt.cachedTokens)} / {compact(pt.inputTokens)}
                              {pt.lowSample ? ` · ${t('desktopDevices.lowSampleTag')}` : ''})
                            </small>
                          </b>
                        ) : (
                          <span className="pd-readout-muted">{t('desktopDevices.noInput')}</span>
                        )}
                      </span>
                    );
                  })}
                </>
              ) : (
                <span className="pd-readout-placeholder">
                  {t('desktopDevices.cacheHitFormula')}
                </span>
              )}
            </div>

            <ChartLegend
              items={legendItems}
              state={seriesState}
              ariaLabel={`${t('desktopDevices.cacheHitTrend')} · ${t('desktopDevices.chartLegend')}`}
              testId="cache-hit-legend"
              trailing={chartGeometry.anyLowSample ? (
                <span className="pd-low-sample-hint">
                  <i className="pd-hollow-dot-swatch" aria-hidden="true" />
                  {t('desktopDevices.lowSampleHint')}
                </span>
              ) : null}
            />
          </div>

          <div className="pd-cache-side">
            <table className="pd-cache-side-table" aria-label={t('desktopDevices.cacheHitTrend')}>
              <thead>
                <tr>
                  <th scope="col">{cacheBy === 'family' ? t('desktopDevices.groupFamily') : t('desktopDevices.model')}</th>
                  <th scope="col">{t('desktopDevices.totalInput')}</th>
                  <th scope="col">{t('desktopDevices.compCacheRead')}</th>
                  <th scope="col">{t('desktopDevices.hitRateColumn')}</th>
                  <th scope="col">{t('desktopDevices.deltaColumn')}</th>
                </tr>
              </thead>
              <tbody>
                {series.map(s => {
                  const wholeRate = cacheHitRate(s.totalCached, s.totalInput);
                  const delta = range !== 'all' && kpis.previous.hasData && s.totalInput >= MIN_CACHE_DELTA_INPUT && s.prevInput >= MIN_CACHE_DELTA_INPUT
                    ? formatDeltaPoints(wholeRate, s.prevRate)
                    : null;
                  const hidden = seriesState.isHidden(s.id);
                  const highlighted = seriesState.isHighlighted(s.id);
                  const dimmed = seriesState.isDimmed(s.id);
                  return (
                    <tr
                      key={s.id}
                      className={highlighted ? 'is-active' : undefined}
                      data-hidden={hidden || undefined}
                      data-dimmed={dimmed || undefined}
                      onMouseEnter={() => { if (!hidden) seriesState.setHighlighted(s.id); }}
                      onMouseLeave={() => seriesState.setHighlighted(null)}
                      onClick={() => seriesState.toggle(s.id)}
                    >
                      <th scope="row">
                        <span className="pd-cache-side-name">
                          <i style={{ background: hidden ? 'transparent' : s.color, borderColor: s.color }} />
                          <span title={s.label}>{cacheBy === 'model' ? <MiddleName name={s.label} /> : s.label}</span>
                        </span>
                      </th>
                      <td title={exact(s.totalInput)}>{compact(s.totalInput)}</td>
                      <td title={exact(s.totalCached)}>{compact(s.totalCached)}</td>
                      <td><b>{formatPercent(wholeRate)}</b></td>
                      <td className="pd-cache-delta">{delta ? `${delta.arrow} ${delta.text}` : '—'}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </section>
  );
}

interface ActivityBand {
  id: string;
  label: string;
  min: number;
  max: number;
  sampleVal: number;
}

function buildActivityBands(maxVal: number, t: ReturnType<typeof useI18n>['t']): ActivityBand[] {
  const bands: ActivityBand[] = [
    { id: 'level-0', label: t('desktopDevices.activityBandZero'), min: 0, max: 0, sampleVal: 0 },
  ];
  if (maxVal <= 0) return bands;
  const steps = Math.min(4, maxVal);
  for (let i = 0; i < steps; i++) {
    const min = i === 0 ? 1 : Math.floor((i * maxVal) / steps) + 1;
    const max = i === steps - 1 ? maxVal : Math.max(min, Math.floor(((i + 1) * maxVal) / steps));
    if (min > maxVal) break;
    const label = min === max
      ? t('desktopDevices.activityBandSingle', { value: exact(min) })
      : t('desktopDevices.activityBandRange', { min: exact(min), max: exact(max) });
    bands.push({ id: `level-${i + 1}`, label, min, max, sampleVal: (min + max) / 2 });
  }
  return bands;
}

function activityBandId(value: number, bands: readonly ActivityBand[]): string {
  if (value <= 0) return 'level-0';
  for (let i = 1; i < bands.length; i++) {
    const b = bands[i]!;
    if (value >= b.min && value <= b.max) return b.id;
  }
  return bands.at(-1)?.id ?? 'level-0';
}

function ActivityHeatmapPanel({
  matrix,
  max,
  totalTurns,
  buckets,
  granularity,
  showWeekdayGrid,
  timeZone,
  supportedCount,
  unsupported,
}: {
  matrix: number[][];
  max: number;
  totalTurns: number;
  buckets: MergedSeriesBucket[];
  granularity: SeriesGranularity;
  showWeekdayGrid: boolean;
  timeZone: string;
  supportedCount: number;
  unsupported: string[];
}) {
  const { t } = useI18n();
  const [asTable, setAsTable] = useState(false);
  const [selectedCell, setSelectedCell] = useState<{ day: number; hour: number } | null>(null);
  const [selectedStrip, setSelectedStrip] = useState<number | null>(null);

  const weekdays = [
    t('desktopDevices.weekday0'),
    t('desktopDevices.weekday1'),
    t('desktopDevices.weekday2'),
    t('desktopDevices.weekday3'),
    t('desktopDevices.weekday4'),
    t('desktopDevices.weekday5'),
    t('desktopDevices.weekday6'),
  ];

  const stripTotal = useMemo(() => buckets.reduce((sum, b) => sum + b.turns, 0), [buckets]);
  const stripMax = useMemo(() => Math.max(0, ...buckets.map(b => b.turns)), [buckets]);
  const stripPeakIdx = useMemo(() => {
    if (stripMax <= 0) return -1;
    return buckets.findIndex(b => b.turns === stripMax);
  }, [buckets, stripMax]);
  const multiDay = useMemo(() => spansMultipleLocalDates(buckets, timeZone), [buckets, timeZone]);
  const dupes = useMemo(() => duplicateLocalBucketKeys(buckets, timeZone), [buckets, timeZone]);
  const stripTicks = useMemo(() => selectVisibleTicks(buckets, granularity, timeZone, 340), [buckets, granularity, timeZone]);
  const fullLabel = (b: MergedSeriesBucket) => formatBucketFullLabel(b, granularity, timeZone, t, { multiDay, duplicates: dupes });

  const effectiveMax = showWeekdayGrid ? max : stripMax;
  const effectiveTotal = showWeekdayGrid ? totalTurns : stripTotal;

  const cellColor = (value: number) => {
    if (value <= 0 || effectiveMax <= 0) return 'var(--theme-hover)';
    const pct = Math.round(18 + (value / effectiveMax) * 82);
    return `color-mix(in oklch, var(--theme-accent-solid) ${pct}%, var(--theme-hover))`;
  };

  const bands = useMemo(() => buildActivityBands(effectiveMax, t), [effectiveMax, t]);
  const bandIds = useMemo(() => bands.map(b => b.id), [bands]);
  const seriesState = useChartSeriesState(showWeekdayGrid ? 'activity-grid' : 'activity-strip', bandIds);

  const bandLegendItems: ChartLegendItem[] = useMemo(
    () => bands.map(b => ({
      id: b.id,
      label: b.label,
      color: cellColor(b.sampleVal),
      shape: 'cell',
    })),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [bands, effectiveMax],
  );

  const activeStripIdx = selectedStrip != null && selectedStrip < buckets.length ? selectedStrip : null;

  return (
    <section className="pd-chart-panel pd-heatmap-panel" data-testid="activity-heatmap-panel">
      <header className="pd-trend-panel-head">
        <div className="pd-trend-panel-title">
          <h3>{t('desktopDevices.activeHours')}</h3>
          <FleetPartialInfo supportedCount={supportedCount} unsupported={unsupported} />
          <span className="pd-trend-panel-sub">{t('desktopDevices.activeHoursSub', { timeZone })}</span>
        </div>
        <button
          type="button"
          className="pd-table-toggle"
          aria-pressed={asTable}
          onClick={() => setAsTable(v => !v)}
        >
          {t('desktopDevices.viewAsTable')}
        </button>
      </header>

      <FleetUnavailableNotice supportedCount={supportedCount} unsupported={unsupported} allMessage={t('desktopDevices.dimensionAllNeedUpdate')} />

      {supportedCount === 0 ? null : effectiveTotal === 0 ? (
        <div className="pd-chart-empty">{t('desktopDevices.usageNoTimes')}</div>
      ) : !showWeekdayGrid ? (
        asTable ? (
          <div className="pd-chart-data-table-wrap">
            <table className="pd-chart-data-table">
              <thead>
                <tr>
                  <th scope="col">{t('desktopDevices.byTimeBucket')}</th>
                  <th scope="col">{t('desktopDevices.turnsColumn')}</th>
                </tr>
              </thead>
              <tbody>
                {buckets.map(bucket => (
                  <tr key={bucket.key}>
                    <th scope="row">{fullLabel(bucket)}</th>
                    <td>{bucket.turns > 0 ? exact(bucket.turns) : '·'}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <div className="pd-heatmap-body pd-activity-strip-body" data-testid="activity-strip">
            <div
              className="pd-activity-strip-cells"
              role="group"
              aria-label={t('desktopDevices.activityStripLabel')}
              style={{ gridTemplateColumns: `repeat(${Math.max(1, buckets.length)}, minmax(0, 1fr))` }}
            >
              {buckets.map((bucket, idx) => {
                const label = t('desktopDevices.chartValue', { period: fullLabel(bucket), values: turns(bucket.turns) });
                const isSelected = activeStripIdx === idx;
                const bandId = activityBandId(bucket.turns, bands);
                const hidden = seriesState.isHidden(bandId);
                const highlighted = seriesState.isHighlighted(bandId);
                const dimmed = seriesState.isDimmed(bandId);
                return (
                  <button
                    key={bucket.key}
                    type="button"
                    className={`pd-heatmap-cell pd-strip-cell${isSelected ? ' is-selected' : ''}${bucket.partial ? ' is-partial' : ''}`}
                    data-band={bandId}
                    data-highlighted={highlighted || undefined}
                    data-dimmed={dimmed || undefined}
                    data-hidden={hidden || undefined}
                    style={{ background: cellColor(bucket.turns) }}
                    aria-label={label}
                    title={label}
                    onMouseEnter={() => { setSelectedStrip(idx); if (!hidden) seriesState.setHighlighted(bandId); }}
                    onMouseLeave={() => { setSelectedStrip(prev => (prev === idx ? null : prev)); seriesState.setHighlighted(null); }}
                    onFocus={() => { setSelectedStrip(idx); if (!hidden) seriesState.setHighlighted(bandId); }}
                    onBlur={() => { setSelectedStrip(prev => (prev === idx ? null : prev)); seriesState.setHighlighted(null); }}
                    onClick={() => setSelectedStrip(prev => (prev === idx ? null : idx))}
                  />
                );
              })}
            </div>

            <div className="pd-activity-strip-axis" aria-hidden="true">
              {buckets.map((bucket, idx) => {
                if (!stripTicks.has(idx)) return null;
                const pct = ((idx + 0.5) / Math.max(1, buckets.length)) * 100;
                const align = idx === 0 ? 'start' : idx === buckets.length - 1 ? 'end' : 'center';
                const isNow = idx === buckets.length - 1 && Boolean(bucket.partial);
                return (
                  <span
                    key={bucket.key}
                    className={`pd-strip-tick is-${align}${isNow ? ' is-now' : ''}`}
                    style={{ left: `${pct}%` }}
                  >
                    {formatBucketTick(bucket, idx, buckets, granularity, timeZone, t)}
                  </span>
                );
              })}
            </div>

            {stripPeakIdx >= 0 ? (
              <p className="pd-activity-strip-meta">
                {t('desktopDevices.activityPeak', {
                  period: fullLabel(buckets[stripPeakIdx]!),
                  turns: turns(stripMax),
                })}
              </p>
            ) : null}

            <p className="pd-activity-strip-note">{t('desktopDevices.activityStripNote')}</p>

            <div className="pd-heatmap-footer">
              <span className="pd-heatmap-readout" role="status" aria-live="polite" data-testid="heatmap-readout">
                {activeStripIdx !== null ? (
                  t('desktopDevices.chartValue', {
                    period: fullLabel(buckets[activeStripIdx]!),
                    values: turns(buckets[activeStripIdx]!.turns),
                  })
                ) : (
                  `${exact(stripTotal)} ${t('desktopDevices.turnsColumn')}`
                )}
              </span>
              <ChartLegend
                items={bandLegendItems}
                state={seriesState}
                compact
                ariaLabel={t('desktopDevices.activityLevelsLegend')}
                testId="activity-legend"
              />
            </div>
          </div>
        )
      ) : asTable ? (
        <div className="pd-chart-data-table-wrap">
          <table className="pd-chart-data-table">
            <thead>
              <tr>
                <th scope="col" />
                {Array.from({ length: 24 }, (_, h) => (
                  <th key={h} scope="col">{String(h).padStart(2, '0')}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {weekdays.map((dayName, d) => (
                <tr key={dayName}>
                  <th scope="row">{dayName}</th>
                  {Array.from({ length: 24 }, (_, h) => {
                    const v = matrix[d]?.[h] ?? 0;
                    return <td key={h}>{v > 0 ? v : '·'}</td>;
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="pd-heatmap-body">
          <div className="pd-heatmap-grid" role="grid" aria-label={t('desktopDevices.activeHours')}>
            {weekdays.map((dayName, d) => (
              <div key={dayName} className="pd-heatmap-row" role="row">
                <span className="pd-heatmap-day" role="rowheader">{dayName}</span>
                <div className="pd-heatmap-cells">
                  {Array.from({ length: 24 }, (_, h) => {
                    const v = matrix[d]?.[h] ?? 0;
                    const hourStr = String(h).padStart(2, '0');
                    const label = t('desktopDevices.heatmapCellLabel', { weekday: dayName, hour: hourStr, turns: turns(v) });
                    const isSelected = selectedCell?.day === d && selectedCell?.hour === h;
                    const bandId = activityBandId(v, bands);
                    const hidden = seriesState.isHidden(bandId);
                    const highlighted = seriesState.isHighlighted(bandId);
                    const dimmed = seriesState.isDimmed(bandId);
                    return (
                      <button
                        key={h}
                        type="button"
                        className={`pd-heatmap-cell${isSelected ? ' is-selected' : ''}`}
                        data-band={bandId}
                        data-highlighted={highlighted || undefined}
                        data-dimmed={dimmed || undefined}
                        data-hidden={hidden || undefined}
                        style={{ background: cellColor(v) }}
                        aria-label={label}
                        title={label}
                        onMouseEnter={() => { setSelectedCell({ day: d, hour: h }); if (!hidden) seriesState.setHighlighted(bandId); }}
                        onMouseLeave={() => { setSelectedCell(prev => (prev?.day === d && prev?.hour === h ? null : prev)); seriesState.setHighlighted(null); }}
                        onFocus={() => { setSelectedCell({ day: d, hour: h }); if (!hidden) seriesState.setHighlighted(bandId); }}
                        onBlur={() => { setSelectedCell(prev => (prev?.day === d && prev?.hour === h ? null : prev)); seriesState.setHighlighted(null); }}
                        onClick={() => setSelectedCell(prev => (prev?.day === d && prev?.hour === h ? null : { day: d, hour: h }))}
                      />
                    );
                  })}
                </div>
              </div>
            ))}
          </div>

          <div className="pd-heatmap-axis" aria-hidden="true">
            <span />
            <div className="pd-heatmap-ticks">
              <span>00</span>
              <span>06</span>
              <span>12</span>
              <span>18</span>
              <span>23</span>
            </div>
          </div>

          <div className="pd-heatmap-footer">
            <span className="pd-heatmap-readout" role="status" aria-live="polite" data-testid="heatmap-readout">
              {selectedCell ? (
                t('desktopDevices.heatmapCellLabel', {
                  weekday: weekdays[selectedCell.day]!,
                  hour: String(selectedCell.hour).padStart(2, '0'),
                  turns: turns(matrix[selectedCell.day]?.[selectedCell.hour] ?? 0),
                })
              ) : (
                `${exact(totalTurns)} ${t('desktopDevices.turnsColumn')}`
              )}
            </span>
            <ChartLegend
              items={bandLegendItems}
              state={seriesState}
              compact
              ariaLabel={t('desktopDevices.activityLevelsLegend')}
              testId="activity-legend"
            />
          </div>
        </div>
      )}
    </section>
  );
}

export interface UsageTrendsProps {
  sources: UsageSource[];
  index: DesktopIndex;
  range: StatsRange;
  windowSpec?: StatsWindowSpec;
  metric: UsageMetric;
  origin: TurnOrigin | '';
  timeZone: string;
  refreshing?: boolean;
}

export function UsageTrends({
  sources,
  index,
  range,
  windowSpec,
  metric,
  origin,
  timeZone,
  refreshing = false,
}: UsageTrendsProps) {
  const activeSpec: StatsWindowSpec = windowSpec ?? { range };
  const showWeekdayGrid = shouldUseWeekdayHeatmap(activeSpec);
  const seriesInfo = useMemo(() => mergeAccountSeries(sources, range, origin, timeZone), [sources, range, origin, timeZone]);
  const activityInfo = useMemo(() => mergeAccountActivity(sources, origin), [sources, origin]);
  const kpis = useMemo(() => mergeAccountKpis(sources, origin), [sources, origin]);
  const breakdowns = useMemo(() => mergeAccountBreakdowns(sources, index, range, metric, origin), [sources, index, range, metric, origin]);
  const deviceNames = useMemo(() => new Map(sources.map(s => [s.deviceId, s.name])), [sources]);

  return (
    <div className="pd-trends" data-testid="usage-trends" data-refreshing={refreshing || undefined}>
      <div className="pd-trends-top-grid">
        <StackedTrendPanel
          buckets={seriesInfo.buckets}
          granularity={seriesInfo.granularity}
          timeZone={timeZone}
          metric={metric}
          unpriced={metric === 'cost' && breakdowns.total.costUsd == null}
          threads={breakdowns.threads}
          deviceNames={deviceNames}
          supportedCount={seriesInfo.supportedCount}
          unsupported={seriesInfo.unsupported}
        />
        <ActivityHeatmapPanel
          matrix={activityInfo.matrix}
          max={activityInfo.max}
          totalTurns={activityInfo.totalTurns}
          buckets={seriesInfo.buckets}
          granularity={seriesInfo.granularity}
          showWeekdayGrid={showWeekdayGrid}
          timeZone={timeZone}
          supportedCount={showWeekdayGrid ? activityInfo.supportedCount : seriesInfo.supportedCount}
          unsupported={showWeekdayGrid ? activityInfo.unsupported : seriesInfo.unsupported}
        />
      </div>

      <CacheHitRatePanel
        buckets={seriesInfo.buckets}
        granularity={seriesInfo.granularity}
        timeZone={timeZone}
        range={range}
        kpis={kpis}
        supportedCount={seriesInfo.supportedCount}
        unsupported={seriesInfo.unsupported}
      />
    </div>
  );
}
