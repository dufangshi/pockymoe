import { useMemo, useState } from 'react';
import { MiddleName } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import {
  cacheHitRate,
  compact,
  duration,
  exact,
  FAMILY_ORDER,
  fixedEntityColor,
  formatDeltaPoints,
  formatPercent,
  money,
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
  mergeAccountEfficiency,
  mergeAccountKpis,
  mergeAccountSeries,
  modelLabel,
  type MergedEfficiencyRow,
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
import { Info } from './UsagePanel';
import type { DesktopIndex } from '../data/types';

type StackMode = 'model' | 'family' | 'thread' | 'device';
type CacheMode = 'family' | 'model';

interface StackSeriesDef {
  id: string;
  label: string;
  color: string;
  total: number;
}

interface CacheSeriesDef {
  id: string;
  label: string;
  color: string;
  totalInput: number;
  totalCached: number;
  prevRate: number | null;
  points: {
    key: string;
    inputTokens: number;
    cachedTokens: number;
    rate: number | null;
  }[];
}

function entryMetric(entry: SeriesEntry | undefined, metric: UsageMetric): number {
  if (!entry) return 0;
  return metric === 'tokens' ? entry.tokens : (entry.costUsd ?? 0);
}

function formatMetricVal(value: number, metric: UsageMetric): string {
  return metric === 'tokens' ? compact(value) : money(value);
}

function formatTtft(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(1)} s`;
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

function StackedTrendPanel({
  buckets,
  granularity,
  timeZone,
  metric,
  threads,
  deviceNames,
  supportedCount,
  unsupported,
}: {
  buckets: MergedSeriesBucket[];
  granularity: SeriesGranularity;
  timeZone: string;
  metric: UsageMetric;
  threads: ThreadTreeNode[];
  deviceNames: Map<string, string>;
  supportedCount: number;
  unsupported: string[];
}) {
  const { t } = useI18n();
  const { chartModelColor, familyColor, deviceColor } = useUsageColors();
  const [stackBy, setStackBy] = useState<StackMode>('model');
  const [asTable, setAsTable] = useState(false);
  const [selected, setSelected] = useState<number | null>(null);

  const { series, matrix, bucketTotals, maxTotal } = useMemo(() => {
    const bucketKeys = buckets.map(b => b.key);
    const seriesTotals = new Map<string, { label: string; color: string; total: number }>();
    const rawGrid: Map<string, number>[] = buckets.map(() => new Map());

    const addCell = (bucketIdx: number, id: string, label: string, color: string, val: number) => {
      if (val <= 0) return;
      const cell = rawGrid[bucketIdx]!;
      cell.set(id, (cell.get(id) ?? 0) + val);
      const cur = seriesTotals.get(id);
      if (cur) cur.total += val;
      else seriesTotals.set(id, { label, color, total: val });
    };

    if (stackBy === 'model') {
      buckets.forEach((bucket, idx) => {
        for (const [modelId, entry] of bucket.byModel) {
          const val = entryMetric(entry, metric);
          if (val <= 0) continue;
          const color = chartModelColor(modelId);
          const isOther = color === 'var(--usage-other)';
          const id = isOther ? '__other__' : modelId;
          const label = isOther ? t('desktopDevices.otherCategory') : modelLabel(modelId);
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
      buckets.forEach((bucket, idx) => {
        for (const [devId, entry] of bucket.byDevice) {
          const val = entryMetric(entry, metric);
          if (val > 0) addCell(idx, devId, deviceNames.get(devId) ?? devId, deviceColor(devId), val);
        }
      });
    } else {
      // Top 6 root threads + "Other" remainder.
      const realThreads = threads.filter(n => !n.isOthers && !n.deleted);
      const sortedThreads = [...realThreads].sort(
        (a, b) => (metric === 'tokens' ? b.total.tokens - a.total.tokens : (b.total.costUsd ?? 0) - (a.total.costUsd ?? 0)),
      );
      const top6 = sortedThreads.slice(0, 6);
      const threadInventory = realThreads.map(n => n.key);
      const bucketIndexByKey = new Map(bucketKeys.map((k, i) => [k, i]));
      const topSumPerBucket = buckets.map(() => 0);

      for (const node of top6) {
        const color = fixedEntityColor(node.key, threadInventory);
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

    let ordered: StackSeriesDef[];
    if (stackBy === 'family') {
      ordered = FAMILY_ORDER
        .filter(f => seriesTotals.has(f))
        .map(f => ({ id: f, ...seriesTotals.get(f)! }));
    } else {
      ordered = [...seriesTotals.entries()]
        .map(([id, v]) => ({ id, ...v }))
        .sort((a, b) => {
          if (a.id === '__other__') return 1;
          if (b.id === '__other__') return -1;
          return b.total - a.total || a.label.localeCompare(b.label);
        });
    }

    const totals = rawGrid.map(cell => [...cell.values()].reduce((s, v) => s + v, 0));
    const max = Math.max(0, ...totals);
    return { series: ordered, matrix: rawGrid, bucketTotals: totals, maxTotal: max };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [buckets, stackBy, metric, threads, deviceNames, granularity, t]);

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
  const left = 48;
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

      {!buckets.length || maxTotal <= 0 ? (
        <div className="pd-chart-empty">{t('desktopDevices.noRangeUsage')}</div>
      ) : asTable ? (
        <div className="pd-chart-data-table-wrap">
          <table className="pd-chart-data-table">
            <thead>
              <tr>
                <th scope="col">{t('desktopDevices.byTimeBucket')}</th>
                {series.map(s => (
                  <th key={s.id} scope="col">{s.label}</th>
                ))}
                <th scope="col">{t('desktopDevices.total')}</th>
              </tr>
            </thead>
            <tbody>
              {buckets.map((bucket, idx) => (
                <tr key={bucket.key}>
                  <th scope="row">{fullLabel(bucket)}</th>
                  {series.map(s => {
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
          <svg
            viewBox={`0 0 ${width} ${height}`}
            role="group"
            aria-label={`${t(titleKey)} · ${t('desktopDevices.stackedBy', { by: stackLabel })}`}
            onMouseLeave={() => setSelected(null)}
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
              const nonZero = series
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
                    return (
                      <rect
                        key={item.s.id}
                        data-trend-segment={item.s.id}
                        x={x}
                        y={Math.max(top, segY)}
                        width={barWidth}
                        height={Math.max(1, segH)}
                        rx={Math.min(1.5, segH / 2)}
                        fill={item.s.color}
                        fillOpacity={isPartial ? 0.72 : 1}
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

          <div className="pd-chart-readout" role="status" aria-live="polite" data-testid="trend-stacked-readout">
            {activeIdx !== null ? (() => {
              const bucket = buckets[activeIdx]!;
              const cell = matrix[activeIdx]!;
              const rows = series.map(s => ({ s, val: cell.get(s.id) ?? 0 })).filter(item => item.val > 0);
              return (
                <>
                  <strong>{fullLabel(bucket)}</strong>
                  <span className="pd-readout-total">{formatMetricVal(bucketTotals[activeIdx] ?? 0, metric)}</span>
                  {rows.length ? rows.map(item => (
                    <span key={item.s.id} className="pd-readout-item">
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

          <div className="pd-legend" data-testid="trend-stacked-legend">
            {series.map(s => (
              <span key={s.id} data-legend-id={s.id}>
                <i style={{ background: s.color }} />
                {s.label}
              </span>
            ))}
            {hasPartial ? <span className="pd-partial-hint">{t('desktopDevices.partialBucketHint')}</span> : null}
          </div>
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
  const { familyColor, chartModelColor } = useUsageColors();
  const [cacheBy, setCacheBy] = useState<CacheMode>('family');
  const [asTable, setAsTable] = useState(false);
  const [selectedBucket, setSelectedBucket] = useState<number | null>(null);
  const [focusedSeries, setFocusedSeries] = useState<string | null>(null);

  const series = useMemo<CacheSeriesDef[]>(() => {
    if (cacheBy === 'family') {
      const out: CacheSeriesDef[] = [];
      for (const fam of FAMILY_ORDER) {
        let totalInput = 0;
        let totalCached = 0;
        const points = buckets.map(bucket => {
          const entry = bucket.byFamily.get(fam);
          const inputTokens = entry?.inputTokens ?? 0;
          const cachedTokens = entry?.cachedTokens ?? 0;
          totalInput += inputTokens;
          totalCached += cachedTokens;
          return {
            key: bucket.key,
            inputTokens,
            cachedTokens,
            rate: cacheHitRate(cachedTokens, inputTokens),
          };
        });
        if (totalInput <= 0) continue;
        const prev = kpis.previous.byFamily.get(fam);
        const prevRate = prev ? cacheHitRate(prev.cachedTokens, prev.inputTokens) : null;
        out.push({
          id: fam,
          label: familyLabel(fam),
          color: familyColor(fam),
          totalInput,
          totalCached,
          prevRate,
          points,
        });
      }
      return out;
    }

    // By model: fold models outside the 12-slot palette into "__other__".
    const modelBuckets = new Map<string, {
      label: string;
      color: string;
      totalInput: number;
      totalCached: number;
      byBucket: Map<string, { input: number; cached: number }>;
      prevInput: number;
      prevCached: number;
    }>();

    const slotOf = (modelId: string) => {
      const color = chartModelColor(modelId);
      const isOther = color === 'var(--usage-other)';
      return {
        id: isOther ? '__other__' : modelId,
        label: isOther ? t('desktopDevices.otherCategory') : modelLabel(modelId),
        color,
      };
    };

    for (const bucket of buckets) {
      for (const [modelId, entry] of bucket.byModel) {
        if (entry.inputTokens <= 0) continue;
        const slot = slotOf(modelId);
        let target = modelBuckets.get(slot.id);
        if (!target) {
          target = { label: slot.label, color: slot.color, totalInput: 0, totalCached: 0, byBucket: new Map(), prevInput: 0, prevCached: 0 };
          modelBuckets.set(slot.id, target);
        }
        target.totalInput += entry.inputTokens;
        target.totalCached += entry.cachedTokens;
        const cell = target.byBucket.get(bucket.key) ?? { input: 0, cached: 0 };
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
        totalInput: m.totalInput,
        totalCached: m.totalCached,
        prevRate: cacheHitRate(m.prevCached, m.prevInput),
        points: buckets.map(bucket => {
          const cell = m.byBucket.get(bucket.key);
          const inputTokens = cell?.input ?? 0;
          const cachedTokens = cell?.cached ?? 0;
          return {
            key: bucket.key,
            inputTokens,
            cachedTokens,
            rate: cacheHitRate(cachedTokens, inputTokens),
          };
        }),
      }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [buckets, cacheBy, kpis.previous, t]);

  const width = 660;
  const height = 228;
  const left = 44;
  const rightPad = 94;
  const top = 16;
  const baseline = 194;
  const plotW = width - left - rightPad;
  const plotH = baseline - top;
  const xFor = (idx: number) => (buckets.length <= 1 ? left + plotW / 2 : left + (idx / (buckets.length - 1)) * plotW);
  const yFor = (rate: number) => baseline - Math.max(0, Math.min(1, rate)) * plotH;
  const multiDay = useMemo(() => spansMultipleLocalDates(buckets, timeZone), [buckets, timeZone]);
  const dupes = useMemo(() => duplicateLocalBucketKeys(buckets, timeZone), [buckets, timeZone]);
  const visibleTicks = useMemo(() => selectVisibleTicks(buckets, granularity, timeZone, plotW), [buckets, granularity, timeZone, plotW]);
  const fullLabel = (b: MergedSeriesBucket) => formatBucketFullLabel(b, granularity, timeZone, t, { multiDay, duplicates: dupes });

  // Build non-bridging SVG path runs per series + collision-avoided end labels.
  const chartGeometry = useMemo(() => {
    const rawEnds: { id: string; label: string; color: string; y: number; rate: number }[] = [];
    const lines = series.map(s => {
      const runs: { x: number; y: number; idx: number; rate: number; partial: boolean }[][] = [];
      let current: { x: number; y: number; idx: number; rate: number; partial: boolean }[] = [];
      s.points.forEach((pt, idx) => {
        if (pt.rate == null) {
          if (current.length) {
            runs.push(current);
            current = [];
          }
        } else {
          current.push({ x: xFor(idx), y: yFor(pt.rate), idx, rate: pt.rate, partial: Boolean(buckets[idx]?.partial) });
        }
      });
      if (current.length) runs.push(current);
      const lastPoint = runs.at(-1)?.at(-1);
      if (lastPoint) {
        rawEnds.push({ id: s.id, label: s.label, color: s.color, y: lastPoint.y, rate: lastPoint.rate });
      }
      const pathSegments: { d: string; dashed: boolean }[] = [];
      for (const run of runs) {
        if (run.length < 2) continue;
        // Split out the final segment if it connects into a partial (in-progress) last bucket so it renders dashed.
        const endsPartial = run.at(-1)!.partial && !run.at(-2)!.partial;
        if (endsPartial && run.length >= 3) {
          const solid = run.slice(0, -1);
          pathSegments.push({ d: solid.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(' '), dashed: false });
          const tail = run.slice(-2);
          pathSegments.push({ d: tail.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(' '), dashed: true });
        } else {
          pathSegments.push({ d: run.map((pt, i) => `${i === 0 ? 'M' : 'L'}${pt.x.toFixed(1)},${pt.y.toFixed(1)}`).join(' '), dashed: endsPartial });
        }
      }
      return { series: s, runs, pathSegments };
    });

    // Vertical collision avoidance for direct end labels.
    const minGap = 13;
    const placed = [...rawEnds].sort((a, b) => a.y - b.y).map(item => ({ ...item, placedY: item.y }));
    for (let i = 1; i < placed.length; i++) {
      if (placed[i]!.placedY < placed[i - 1]!.placedY + minGap) {
        placed[i]!.placedY = placed[i - 1]!.placedY + minGap;
      }
    }
    const maxY = baseline - 2;
    if (placed.length && placed.at(-1)!.placedY > maxY) {
      placed.at(-1)!.placedY = maxY;
      for (let i = placed.length - 2; i >= 0; i--) {
        if (placed[i]!.placedY > placed[i + 1]!.placedY - minGap) {
          placed[i]!.placedY = placed[i + 1]!.placedY - minGap;
        }
      }
    }
    for (const item of placed) {
      item.placedY = Math.max(top + 4, Math.min(maxY, item.placedY));
    }
    return { lines, endLabels: placed };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [series, buckets.length]);

  const activeIdx = selectedBucket != null && selectedBucket < buckets.length ? selectedBucket : null;
  const hitStep = buckets.length > 1 ? plotW / (buckets.length - 1) : plotW;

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
            <button type="button" aria-pressed={cacheBy === 'family'} onClick={() => { setCacheBy('family'); setFocusedSeries(null); }}>
              {t('desktopDevices.groupFamily')}
            </button>
            <button type="button" aria-pressed={cacheBy === 'model'} onClick={() => { setCacheBy('model'); setFocusedSeries(null); }}>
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

      {!series.length ? (
        <div className="pd-chart-empty">{t('desktopDevices.noRangeUsage')}</div>
      ) : asTable ? (
        <div className="pd-chart-data-table-wrap">
          <table className="pd-chart-data-table">
            <thead>
              <tr>
                <th scope="col">{t('desktopDevices.byTimeBucket')}</th>
                {series.map(s => (
                  <th key={s.id} scope="col">{s.label}</th>
                ))}
              </tr>
            </thead>
            <tbody>
              {buckets.map((bucket, idx) => (
                <tr key={bucket.key}>
                  <th scope="row">{fullLabel(bucket)}</th>
                  {series.map(s => {
                    const pt = s.points[idx]!;
                    return (
                      <td key={s.id}>
                        {pt.rate != null ? `${formatPercent(pt.rate)} (${compact(pt.cachedTokens)}/${compact(pt.inputTokens)})` : '—'}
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
            <svg
              className="pd-cache-svg"
              viewBox={`0 0 ${width} ${height}`}
              role="group"
              aria-label={t('desktopDevices.cacheHitTrend')}
              onMouseLeave={() => setSelectedBucket(null)}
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

              {/* Vertical hover/focus crosshair */}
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

              {/* Series lines (segmented at zero-input gaps) & point markers */}
              {chartGeometry.lines.map(({ series: s, runs, pathSegments }) => {
                const dimmed = focusedSeries != null && focusedSeries !== s.id;
                const opacity = dimmed ? 0.22 : 1;
                const solidRunCount = runs.filter(r => r.length >= 2).length;
                return (
                  <g
                    key={s.id}
                    data-cache-series={s.id}
                    data-segment-count={solidRunCount}
                    opacity={opacity}
                  >
                    {pathSegments.map((seg, segIdx) => (
                      <path
                        key={segIdx}
                        d={seg.d}
                        fill="none"
                        stroke={s.color}
                        strokeWidth={focusedSeries === s.id ? 2.6 : 2}
                        strokeDasharray={seg.dashed ? '4 3' : undefined}
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      />
                    ))}
                    {runs.flat().map(pt => (
                      <circle
                        key={pt.idx}
                        data-cache-point={`${s.id}:${pt.idx}`}
                        cx={pt.x}
                        cy={pt.y}
                        r={activeIdx === pt.idx ? 4.5 : 2.8}
                        fill={pt.partial ? 'var(--theme-bg)' : s.color}
                        stroke={pt.partial ? s.color : 'var(--theme-bg)'}
                        strokeWidth={pt.partial ? '1.8' : '1.2'}
                      />
                    ))}
                  </g>
                );
              })}

              {/* Direct end labels (using text token + colour dot, collision-avoided) */}
              {chartGeometry.endLabels.map(end => {
                const dimmed = focusedSeries != null && focusedSeries !== end.id;
                const shortLabel = end.label.length > 10 ? `${end.label.slice(0, 9)}…` : end.label;
                return (
                  <g key={end.id} opacity={dimmed ? 0.3 : 1} className="pd-end-label">
                    <rect x={width - rightPad + 7} y={end.placedY - 3.5} width={6} height={6} rx={1} fill={end.color} />
                    <text x={width - rightPad + 16} y={end.placedY + 3} className="pd-end-label-text">
                      {`${shortLabel} ${Math.round(end.rate * 100)}%`}
                    </text>
                  </g>
                );
              })}

              {/* X-axis labels & interactive hover/focus hit targets */}
              {buckets.map((bucket, idx) => {
                const cx = xFor(idx);
                const hitX = Math.max(left, cx - hitStep / 2);
                const hitW = Math.min(width - rightPad - hitX, idx === 0 || idx === buckets.length - 1 ? hitStep / 2 + 6 : hitStep);
                const summaryText = series
                  .map(s => {
                    const pt = s.points[idx]!;
                    return `${s.label} ${pt.rate != null ? formatPercent(pt.rate) : t('desktopDevices.noInput')}`;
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
            </svg>

            <div className="pd-chart-readout" role="status" aria-live="polite" data-testid="cache-hit-readout">
              {activeIdx !== null ? (
                <>
                  <strong>{fullLabel(buckets[activeIdx]!)}</strong>
                  {series.map(s => {
                    const pt = s.points[activeIdx]!;
                    return (
                      <span key={s.id} className="pd-readout-item">
                        <i style={{ background: s.color }} />
                        <span>{s.label}</span>
                        {pt.rate != null ? (
                          <b>{formatPercent(pt.rate)} <small>({compact(pt.cachedTokens)} / {compact(pt.inputTokens)})</small></b>
                        ) : (
                          <span className="pd-readout-muted">{t('desktopDevices.noInput')}</span>
                        )}
                      </span>
                    );
                  })}
                </>
              ) : (
                <div className="pd-legend">
                  {series.map(s => (
                    <span
                      key={s.id}
                      className="pd-legend-interactive"
                      onMouseEnter={() => setFocusedSeries(s.id)}
                      onMouseLeave={() => setFocusedSeries(null)}
                    >
                      <i style={{ background: s.color }} />
                      {s.label}
                    </span>
                  ))}
                </div>
              )}
            </div>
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
                  const delta = range !== 'all' && kpis.previous.hasData ? formatDeltaPoints(wholeRate, s.prevRate) : null;
                  return (
                    <tr
                      key={s.id}
                      className={focusedSeries === s.id ? 'is-active' : undefined}
                      onMouseEnter={() => setFocusedSeries(s.id)}
                      onMouseLeave={() => setFocusedSeries(null)}
                    >
                      <th scope="row">
                        <span className="pd-cache-side-name">
                          <i style={{ background: s.color }} />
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
        <div className="pd-chart-empty">{t('desktopDevices.noRangeUsage')}</div>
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
                return (
                  <button
                    key={bucket.key}
                    type="button"
                    className={`pd-heatmap-cell pd-strip-cell${isSelected ? ' is-selected' : ''}${bucket.partial ? ' is-partial' : ''}`}
                    style={{ background: cellColor(bucket.turns) }}
                    aria-label={label}
                    title={label}
                    onMouseEnter={() => setSelectedStrip(idx)}
                    onMouseLeave={() => setSelectedStrip(prev => (prev === idx ? null : prev))}
                    onFocus={() => setSelectedStrip(idx)}
                    onBlur={() => setSelectedStrip(prev => (prev === idx ? null : prev))}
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
              <span className="pd-heatmap-scale">
                <span>{t('desktopDevices.heatmapLow')} (0)</span>
                {[0, 0.25, 0.5, 0.75, 1].map(step => (
                  <i key={step} style={{ background: cellColor(step * stripMax) }} />
                ))}
                <span>{t('desktopDevices.heatmapHigh')} ({exact(stripMax)})</span>
              </span>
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
                    return (
                      <button
                        key={h}
                        type="button"
                        className={`pd-heatmap-cell${isSelected ? ' is-selected' : ''}`}
                        style={{ background: cellColor(v) }}
                        aria-label={label}
                        title={label}
                        onMouseEnter={() => setSelectedCell({ day: d, hour: h })}
                        onMouseLeave={() => setSelectedCell(prev => (prev?.day === d && prev?.hour === h ? null : prev))}
                        onFocus={() => setSelectedCell({ day: d, hour: h })}
                        onBlur={() => setSelectedCell(prev => (prev?.day === d && prev?.hour === h ? null : prev))}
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
            <span className="pd-heatmap-scale">
              <span>{t('desktopDevices.heatmapLow')} (0)</span>
              {[0, 0.25, 0.5, 0.75, 1].map(step => (
                <i key={step} style={{ background: cellColor(step * max) }} />
              ))}
              <span>{t('desktopDevices.heatmapHigh')} ({exact(max)})</span>
            </span>
          </div>
        </div>
      )}
    </section>
  );
}

function EfficiencyTablePanel({
  rows,
  supportedCount,
  unsupported,
}: {
  rows: MergedEfficiencyRow[];
  supportedCount: number;
  unsupported: string[];
}) {
  const { t } = useI18n();
  const { usageColor } = useUsageColors();

  return (
    <section className="pd-chart-panel pd-efficiency-panel" data-testid="efficiency-panel">
      <header className="pd-trend-panel-head">
        <div className="pd-trend-panel-title">
          <h3>{t('desktopDevices.efficiencyByModel')}</h3>
          <FleetPartialInfo supportedCount={supportedCount} unsupported={unsupported} />
          <span className="pd-trend-panel-sub">{t('desktopDevices.efficiencyNote')}</span>
        </div>
      </header>

      <FleetUnavailableNotice supportedCount={supportedCount} unsupported={unsupported} allMessage={t('desktopDevices.dimensionAllNeedUpdate')} />

      {supportedCount === 0 ? null : !rows.length ? (
        <div className="pd-chart-empty">{t('desktopDevices.noModels')}</div>
      ) : (
        <div className="pd-eff-table-wrap">
          <table className="pd-eff-table">
            <thead>
              <tr>
                <th scope="col">{t('desktopDevices.model')}</th>
                <th scope="col">{t('desktopDevices.turnsColumn')}</th>
                <th scope="col">{t('desktopDevices.combinedOutputSpeed')}</th>
                <th scope="col">{t('desktopDevices.firstTokenTime')}</th>
                <th scope="col">{t('desktopDevices.successRate')}</th>
                <th scope="col">{t('desktopDevices.avgTurn')}</th>
              </tr>
            </thead>
            <tbody>
              {rows.map(row => {
                const speedHint = row.speedTurns > 0
                  ? t('desktopDevices.speedSampleDetail', { turns: exact(row.speedTurns), tokens: compact(row.speedOutputTokens) })
                  : t('desktopDevices.insufficientSpeedSamples');
                const ttftHint = row.firstTokenRequests > 0
                  ? t('desktopDevices.ttftSampleDetail', { requests: exact(row.firstTokenRequests) })
                  : t('desktopDevices.insufficientSpeedSamples');
                return (
                  <tr key={row.model}>
                    <th scope="row" aria-label={row.label}>
                      <span className="pd-model-name" data-muted={row.model === '<synthetic>' || undefined}>
                        <i style={{ background: usageColor(row.model) }} />
                        <MiddleName name={row.label} />
                      </span>
                    </th>
                    <td>{exact(row.turns)}</td>
                    <td>
                      <span className="pd-usage-number">
                        <span>{row.combinedSpeedTokPerSec != null ? t('desktopDevices.tokPerSec', { value: Math.round(row.combinedSpeedTokPerSec) }) : '—'}</span>
                        <span><Info message={speedHint} /></span>
                      </span>
                    </td>
                    <td>
                      <span className="pd-usage-number">
                        <span>{row.avgFirstTokenMs != null ? formatTtft(row.avgFirstTokenMs) : '—'}</span>
                        <span><Info message={ttftHint} /></span>
                      </span>
                    </td>
                    <td>{formatPercent(row.successRate)}</td>
                    <td>{duration(row.avgDurationMs)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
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
  const efficiencyInfo = useMemo(() => mergeAccountEfficiency(sources, origin), [sources, origin]);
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

      <EfficiencyTablePanel
        rows={efficiencyInfo.rows}
        supportedCount={efficiencyInfo.supportedCount}
        unsupported={efficiencyInfo.unsupported}
      />
    </div>
  );
}
