import { useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { ChevronDown, ChevronLeft, ChevronRight } from 'lucide-react';
import { deviceSettingsHref } from '../../lib/devicesRoute';
import { ErrorMark, MiddleName } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { ChartLegend, useChartSeriesState, type ChartLegendItem } from './ChartLegend';
import { compact, exact, type StatsRange, type StatsWindowSpec, type TurnOrigin } from './model';
import { StaleDevicesBanner, type StaleDeviceEntry } from './StaleDevicesBanner';
import {
  costLabel,
  mergeAccountBreakdowns,
  mergeAccountEfficiency,
  mergeAccountKpis,
  mergeAccountSeries,
  mergeModelDeviceBreakdown,
  metricValue,
  type BreakdownDimension,
  type MergedEfficiencyRow,
  type UsageMetric,
  type UsageRow,
  type UsageSource,
} from './usage';
import { PriceCoverageInfo, UsageBreakdown } from './UsageBreakdown';
import { useUsageColors } from './UsageColors';
import { MODEL_PRICING_HREF, UsageEmpty } from './UsageEmpty';
import { UsageKpis } from './UsageKpis';
import { UsageMap } from './UsageMap';
import { UsageBreakdownSkeleton, UsageKpisSkeleton, UsageProgressBar, type UsageLoadingInfo } from './UsageSkeleton';
import type { DesktopIndex } from '../data/types';

export function Info({ message, label, action }: { message: string; label?: string | undefined; action?: { label: string; onClick(): void } | undefined }) {
  return <ErrorMark className="pd-info" kind="unavailable" message={message} label={label ?? message} announce={false} secondaryAction={action} />;
}

/** Devices per page in the usage list. */
const DEVICES_PER_PAGE = 8;

export function UsagePanel({ sources, index, range, windowSpec, timeZone = 'UTC', metric, onMetric, origin, filters, onShowAll, onAllOrigins, onNewThread, onOpenUpdateAll, loading, children }: {
  sources: UsageSource[]; index: DesktopIndex; range: StatsRange; windowSpec?: StatsWindowSpec; timeZone?: string; metric: UsageMetric; onMetric(value: UsageMetric): void; origin: TurnOrigin | ''; filters?: ReactNode; onShowAll?(): void; onAllOrigins?: (() => void) | undefined; onNewThread?: (() => void) | undefined; onOpenUpdateAll?: (() => void) | undefined; loading?: UsageLoadingInfo | undefined;
  /** The charts over time, left out with the rest when there is nothing to draw. */
  children?: ReactNode;
}) {
  const { t, formatNumber } = useI18n();
  const activeSpec: StatsWindowSpec = windowSpec ?? { range };
  const isLoading = Boolean(loading && loading.total > 0 && loading.done < loading.total);
  const hasUsableData = sources.some(source => Boolean(source.summary) || Boolean(!source.summary && source.activity && range === 'all' && !origin));
  const showSkeleton = isLoading && !hasUsableData;
  // In-flight devices without cached data stay out of "missing" until they settle.
  const activeSources = isLoading && loading
    ? sources.filter(source => Boolean(source.summary) || Boolean(!source.summary && source.activity && range === 'all' && !origin) || !loading.pendingIds.has(source.deviceId))
    : sources;
  const data = mergeAccountBreakdowns(activeSources, index, range, metric, origin);
  const kpis = mergeAccountKpis(activeSources, origin);
  const efficiencyInfo = useMemo(() => mergeAccountEfficiency(activeSources, origin), [activeSources, origin]);
  const efficiencyByModel = useMemo(() => {
    const map = new Map<string, MergedEfficiencyRow>();
    for (const row of efficiencyInfo.rows) map.set(row.model, row);
    return map;
  }, [efficiencyInfo.rows]);
  const modelDeviceInfo = useMemo(
    () => mergeModelDeviceBreakdown(activeSources, metric, origin),
    [activeSources, metric, origin],
  );
  const hasAnySummary = activeSources.some(source => Boolean(source.summary && (!origin || source.summary.origin === origin)));
  const seriesInfo = mergeAccountSeries(activeSources, range, origin, timeZone);
  const { deviceColor, usageColor } = useUsageColors(index.devices.map(device => device.id).concat(sources.map(source => source.deviceId)), data.models.map(row => row.id));
  const [dimension, setDimension] = useState<BreakdownDimension>('model');
  const [viewMode, setViewMode] = useState<'table' | 'map'>('table');
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const anchor = useRef<{ element: HTMLElement; top: number } | null>(null);
  useLayoutEffect(() => {
    if (anchor.current) {
      const { element, top } = anchor.current;
      // Restore the clicked row after scroll anchoring/clamping, including collapse.
      let parent = element.parentElement;
      while (parent && parent.scrollHeight <= parent.clientHeight) parent = parent.parentElement;
      const delta = element.getBoundingClientRect().top - top;
      if (delta) { if (parent) parent.scrollTop += delta; else window.scrollBy(0, delta); }
      anchor.current = null;
    }
  }, [expanded]);
  const [page, setPage] = useState(0);
  const value = (row: UsageRow) => row.unknown || metric === 'tokens' && row.tokenUnknown && !row.tokens ? '—' : metric === 'tokens' ? compact(row.tokens) : costLabel(row);
  const breakdown = (row: UsageRow) => row.tokenUnknown && !row.tokens ? t('desktopDevices.unknownUsage') : t('desktopDevices.usageBreakdown', { input: row.inputTokens == null ? '—' : exact(row.inputTokens), read: row.cachedTokens == null ? '—' : exact(row.cachedTokens), write: row.cacheWriteTokens == null ? '—' : exact(row.cacheWriteTokens), output: row.outputTokens == null ? '—' : exact(row.outputTokens), reasoning: row.reasoningTokens == null ? '—' : exact(row.reasoningTokens) });
  const originHint = t('desktopDevices.turnOrigins', Object.fromEntries(Object.entries(data.origins).map(([key, count]) => [key, exact(count)])));
  const exactCost = (row: UsageRow) => row.costUsd == null ? '—' : `${row.unpricedTokens || row.partial ? '≥ ' : ''}$${formatNumber(row.costUsd, { maximumSignificantDigits: 12 })}`;
  const fullValue = (row: UsageRow) => row.unknown || metric === 'tokens' && row.tokenUnknown && !row.tokens ? '—' : metric === 'tokens' ? `${exact(row.tokens)} ${t('desktopDevices.tokens')}` : exactCost(row);
  const modelName = (row: UsageRow) => <span className="pd-model-name" data-muted={row.id === '<synthetic>' || undefined}><i style={{ background: usageColor(row.id) }} /><MiddleName name={row.label || t('desktopDevices.unknownModel')} /><Info label={t('desktopDevices.fullModelName')} message={row.label} /></span>;
  const usageNumber = (content: ReactNode, info?: ReactNode) => <span className="pd-usage-number"><span>{content}</span><span>{info}</span></span>;
  const modelNumbers = (row: UsageRow, deviceId: string) => {
    const devEntry = modelDeviceInfo.byModel.get(row.id)?.filter(d => d.deviceId === deviceId);
    return <><td data-label={t('desktopDevices.turnsColumn')} title={originHint}>{compact(row.turns)}</td><td data-label={t('desktopDevices.tokens')}>{usageNumber(<span title={exact(row.tokens)}>{row.tokenUnknown && !row.tokens ? '—' : compact(row.tokens)}</span>, <Info message={breakdown(row)} />)}</td><td data-label={t('desktopDevices.cost')} title={exactCost(row)}>{usageNumber(costLabel(row), row.costUsd == null || row.unpricedTokens || row.partial ? <PriceCoverageInfo row={row} devices={devEntry} onOpenUpdateAll={onOpenUpdateAll} /> : null)}</td></>;
  };
  // A device with no usage in this range is not news, and one with no statistics is only counted.
  const used = data.devices.filter(row => !row.unknown && metricValue(row, metric) > 0);
  const deviceLegendIds = useMemo(() => used.map(d => d.id), [used]);
  const deviceSeriesState = useChartSeriesState('device-usage', deviceLegendIds);
  const visibleUsed = used.filter(d => !deviceSeriesState.isHidden(d.id));
  const maximum = Math.max(1, ...visibleUsed.map(row => metricValue(row, metric)));
  const missing = data.devices.filter(row => row.unknown).length;
  const pages = Math.max(1, Math.ceil(visibleUsed.length / DEVICES_PER_PAGE)), shownPage = Math.min(page, pages - 1);
  const visible = visibleUsed.slice(shownPage * DEVICES_PER_PAGE, (shownPage + 1) * DEVICES_PER_PAGE);
  const deviceLegendItems: ChartLegendItem[] = useMemo(
    () => used.map(d => ({
      id: d.id,
      label: d.label,
      color: deviceColor(d.id),
      value: value(d),
      shape: 'bar',
    })),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [used, metric, deviceColor],
  );
  const cachedSummaries = activeSources.filter(source => Boolean(source.summary));
  const allShownRefreshing = isLoading && Boolean(loading) && cachedSummaries.length > 0 && cachedSummaries.every(source => loading!.refreshingIds.has(source.deviceId));
  // Nothing to count, or no device that can be read: one sentence with a way on, no empty charts.
  const unread = Boolean(data.total.unknown);
  const isEmpty = !isLoading && (unread || data.total.turns === 0 && data.models.length === 0);
  // Deduplicate stale/fallback devices into one compact notice with disclosure + update links.
  const settledSummaries = activeSources.filter(source => Boolean(source.summary && (!origin || source.summary.origin === origin)));
  const { staleEntries, updatedFleetCount } = useMemo(() => {
    const byId = new Map<string, StaleDeviceEntry>();
    let updated = 0;
    for (const source of settledSummaries) {
      const s = source.summary!;
      const missingBreakdown = !Array.isArray(s.byThread) && !Array.isArray(s.byFamily) && !Array.isArray(s.series) && !Array.isArray(s.activity) && !Array.isArray(s.efficiency);
      const hasFallback = Boolean(s.fallbackFromRange && s.range !== s.fallbackFromRange);
      if (!missingBreakdown) updated++;
      if (missingBreakdown || hasFallback) {
        byId.set(source.deviceId, {
          deviceId: source.deviceId,
          name: source.name,
          missingBreakdown,
          ...(hasFallback ? { fallbackFrom: s.fallbackFromRange!, fallbackTo: s.range } : {}),
        });
      }
    }
    const list = [...byId.values()].sort((a, b) => a.name.localeCompare(b.name));
    // Only warn about missing breakdowns when mixed with updated devices, or whenever any device fell back to another range.
    const showEntries = list.filter(item => Boolean(item.fallbackFrom) || updated > 0);
    return { staleEntries: showEntries, updatedFleetCount: updated };
  }, [settledSummaries]);

  const unsupportedNotice = dimension === 'thread'
    ? { allUnsupported: data.threadsSupported === 0 && data.threadsUnsupported.length > 0, supportedCount: data.threadsSupported, unsupportedDevices: data.threadsUnsupported }
    : dimension === 'agent'
      ? { allUnsupported: data.agentsSupported === 0 && data.agentsUnsupported.length > 0, supportedCount: data.agentsSupported, unsupportedDevices: data.agentsUnsupported }
      : dimension === 'family'
        ? { allUnsupported: data.familiesSupported === 0 && data.familiesUnsupported.length > 0, supportedCount: data.familiesSupported, unsupportedDevices: data.familiesUnsupported }
        : { allUnsupported: false, supportedCount: activeSources.length, unsupportedDevices: [] as string[] };
  const missingNote = missing ? <span className="pd-usage-missing">{t('desktopDevices.usageMissingDevices', { count: missing })}<Info message={t('desktopDevices.usageMissingHint')} action={onOpenUpdateAll ? { label: t('desktopDevices.updateAll'), onClick: onOpenUpdateAll } : undefined} /></span> : null;
  return <><section className="pd-account-usage" aria-label={t('desktopDevices.accountUsage')}>
    <header className="pd-usage-header">
      <h2>{t('desktopDevices.accountUsage')}</h2>
      <Info message={`${t('desktopDevices.usageDefinition')} ${originHint}${data.partial ? ` ${t('desktopDevices.usagePartial')}` : ''}`} />
      {isLoading && loading ? <span className="pd-reading-status" role="status">{t('desktopDevices.readingDevices', { count: loading.total, done: loading.done })}</span> : null}
      {allShownRefreshing ? <span className="pd-updating-badge" title={t('desktopDevices.cachedUpdatingNote')}>{t('desktopDevices.updating')}</span> : null}
      <div className="pd-usage-filters">{filters}<div className="pd-segment" role="group" aria-label={t('desktopDevices.usageMetric')}><button aria-pressed={metric === 'tokens'} onClick={() => onMetric('tokens')}>{t('desktopDevices.byTokens')}</button><button aria-pressed={metric === 'cost'} onClick={() => onMetric('cost')}>{t('desktopDevices.byCost')}</button></div></div>
    </header>
    {isLoading && loading ? <UsageProgressBar total={loading.total} done={loading.done} /> : null}
    {!showSkeleton ? <StaleDevicesBanner entries={staleEntries} updatedCount={updatedFleetCount} activeSpec={activeSpec} /> : null}
    {showSkeleton ? <><UsageKpisSkeleton /><UsageBreakdownSkeleton pendingNames={loading?.pendingNames ?? []} /></> : isEmpty ? <>
      <UsageEmpty unread={unread} devices={activeSources} range={range} origin={origin} onShowAll={onShowAll} onAllOrigins={onAllOrigins} onNewThread={onNewThread} onOpenUpdateAll={onOpenUpdateAll} />
      {missingNote && !unread ? <footer className="pd-usage-footer">{missingNote}</footer> : null}
    </> : <>
    {hasAnySummary ? <UsageKpis kpis={kpis} range={range} refreshing={allShownRefreshing} /> : null}
    <UsageBreakdown
      dimension={dimension}
      onDimension={setDimension}
      viewMode={viewMode}
      onViewMode={setViewMode}
      showMapToggle
      metric={metric}
      range={range}
      models={data.models}
      efficiencyByModel={efficiencyByModel}
      modelDevicesByModel={modelDeviceInfo.byModel}
      accountUnpricedDevices={modelDeviceInfo.accountUnpricedDevices}
      onOpenUpdateAll={onOpenUpdateAll}
      totalSpeedTokPerSec={kpis.combinedSpeedTokPerSec}
      threads={data.threads}
      workspaces={data.workspaces}
      devices={data.devices}
      agents={data.agents}
      families={data.families}
      originRows={data.originRows}
      total={data.total}
      partial={data.partial}
      origins={data.origins}
      multiDevice={sources.length > 1}
      unsupportedNotice={unsupportedNotice}
      bucketKeys={seriesInfo.buckets.map(b => b.key)}
      buckets={seriesInfo.buckets}
      granularity={seriesInfo.granularity}
      timeZone={timeZone}
      refreshing={allShownRefreshing}
      renderMap={({ rows, threads, totalMetric }) => (
        <UsageMap
          dimension={dimension}
          metric={metric}
          rows={rows}
          threads={threads}
          totalMetric={totalMetric}
          multiDevice={sources.length > 1}
          refreshing={allShownRefreshing}
        />
      )}
    />
    <section className="pd-device-usage" aria-label={t('desktopDevices.usageByDevice')}><header><h3>{t('desktopDevices.usageByDevice')}</h3>{data.partial ? <Info message={t('desktopDevices.usagePartial')} /> : null}</header>
      {!used.length && !missing && !isLoading ? <p className="pd-row-empty">{metric === 'cost' && data.total.costUsd == null
        ? <>{t('desktopDevices.usageNoPrices')} <Link className="pd-link" to={MODEL_PRICING_HREF}>{t('desktopDevices.setPrices')}</Link></>
        : t('desktopDevices.usageNoTokens')}</p> : null}
      {used.length > 0 && deviceSeriesState.allHidden ? <p className="pd-row-empty">{t('desktopDevices.allSeriesHidden')}</p> : null}
      {visible.map(device => {
        const refreshing = Boolean(loading?.refreshingIds.has(device.id));
        const highlighted = deviceSeriesState.isHighlighted(device.id);
        const dimmed = deviceSeriesState.isDimmed(device.id);
        return <div
          className={`pd-usage-device${refreshing ? ' is-refreshing' : ''}`}
          key={device.id}
          data-refreshing={refreshing || undefined}
          data-highlighted={highlighted || undefined}
          data-dimmed={dimmed || undefined}
        >
          <button
            className="pd-usage-device-row"
            aria-expanded={expanded.has(device.id)}
            aria-label={`${device.label} · ${fullValue(device)}`}
            title={`${device.label} · ${fullValue(device)}`}
            {...deviceSeriesState.seriesProps(device.id)}
            onClick={event => { anchor.current = { element: event.currentTarget, top: event.currentTarget.getBoundingClientRect().top }; setExpanded(previous => { const next = new Set(previous); if (next.has(device.id)) next.delete(device.id); else next.add(device.id); return next; }); }}
          >
            {expanded.has(device.id) ? <ChevronDown size={12} aria-hidden /> : <ChevronRight size={12} aria-hidden />}<span className="pd-usage-label" title={device.label}>{device.label}{refreshing ? <span className="pd-updating-badge">{t('desktopDevices.updating')}</span> : null}</span><span className="pd-horizontal-track"><i style={{ width: `${metricValue(device, metric) / maximum * 100}%`, background: deviceColor(device.id) }} /></span><b>{value(device)}</b></button>
          {expanded.has(device.id) ? <div className="pd-device-details">
            <section aria-label={`${device.label} · ${t('desktopDevices.model')}`}>{!device.modelHistory || !device.models.length ? <h4>{t('desktopDevices.model')}</h4> : null}
              {device.modelHistory ? device.models.length ? <table className="pd-usage-table pd-device-models"><thead><tr><th scope="col">{t('desktopDevices.model')}</th><th scope="col">{t('desktopDevices.turnsColumn')}</th><th scope="col" aria-sort={metric === 'tokens' ? 'descending' : 'none'}>{t('desktopDevices.tokens')}</th><th scope="col" aria-sort={metric === 'cost' ? 'descending' : 'none'}>{t('desktopDevices.cost')}</th></tr></thead><tbody>{device.models.map(row => <tr key={row.id}><th scope="row" aria-label={row.label}>{modelName(row)}</th>{modelNumbers(row, device.id)}</tr>)}</tbody></table> : <p className="pd-row-empty">{t('desktopDevices.noModels')}</p> : <p className="pd-row-empty">{t('desktopDevices.noDeviceModels')} <Link className="pd-link" to={deviceSettingsHref(device.id, 'device')}>{t('desktopDevices.updateDeviceLink')}</Link></p>}
            </section>
            <section className="pd-workspace-usage" aria-label={`${device.label} · ${t('desktopDevices.workspaceUsage')}`}><h4>{t('desktopDevices.workspace')}</h4>{device.workspaces.map(workspace => <Link key={workspace.id} to={`/devices/${encodeURIComponent(device.id)}/threads?workspaceId=${encodeURIComponent(workspace.id)}`}><span title={workspace.label}>{workspace.label}</span><span className="pd-horizontal-track"><i style={{ width: `${metricValue(workspace, metric) / maximum * 100}%`, background: deviceColor(device.id) }} /></span><b title={fullValue(workspace)}>{value(workspace)}</b></Link>)}{!device.workspaces.length ? <span className="pd-row-empty">{t('desktopDevices.noWorkspaces')}</span> : null}</section>
          </div> : null}
        </div>;
      })}
      {used.length > 1 ? (
        <ChartLegend
          items={deviceLegendItems}
          state={deviceSeriesState}
          compact
          ariaLabel={`${t('desktopDevices.usageByDevice')} · ${t('desktopDevices.chartLegend')}`}
          testId="device-usage-legend"
        />
      ) : null}
      {pages > 1 || missing ? <footer className="pd-usage-footer">
        {missingNote ?? <span />}
        {pages > 1 ? <span className="pd-pager"><button aria-label={t('desktopDevices.usagePrevious')} title={t('desktopDevices.usagePrevious')} disabled={shownPage === 0} onClick={() => setPage(shownPage - 1)}><ChevronLeft size={13} aria-hidden /></button><span>{t('desktopDevices.usagePage', { page: shownPage + 1, pages })}</span><button aria-label={t('desktopDevices.usageNext')} title={t('desktopDevices.usageNext')} disabled={shownPage === pages - 1} onClick={() => setPage(shownPage + 1)}><ChevronRight size={13} aria-hidden /></button></span> : null}
      </footer> : null}
      {isLoading && loading && loading.pendingNames.length > 0 ? <p className="pd-loading-devices-note">{t('desktopDevices.readingPendingDevices', { devices: loading.pendingNames.join(' · ') })}</p> : null}
    </section>
    </>}
  </section>{isEmpty ? null : children}</>;
}
