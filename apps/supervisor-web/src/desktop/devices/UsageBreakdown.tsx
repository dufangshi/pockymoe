import { Fragment, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import { ArrowUpRight, ChevronDown, ChevronRight, Search, X } from 'lucide-react';
import { AgentChip, ErrorMark, MiddleName, themeAgentKey, useAgentArt } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { devicePageHref, deviceSettingsHref } from '../../lib/devicesRoute';
import { threadHref } from '../../lib/relayRoutes';
import { ChartLegend, useChartSeriesState, type ChartLegendItem } from './ChartLegend';
import {
  age,
  cacheHitRate,
  compact,
  duration,
  exact,
  formatPercent,
  MAX_PALETTE_SLOTS,
  money,
  type ModelFamily,
  type SeriesGranularity,
  type StatsRange,
  type ThreadModelUsage,
  type TurnOrigin,
  type UsageValues,
} from './model';
import {
  compositionSegments,
  costLabel,
  metricValue,
  modelLabel,
  shortModelLabel,
  type BreakdownDimension,
  type MergedEfficiencyRow,
  type ModelDeviceBreakdown,
  type ThreadTreeNode,
  type UsageMetric,
  type UsageRow,
} from './usage';
import { useUsageColors } from './UsageColors';
import {
  formatBucketFullLabel,
  formatBucketTick,
  spansMultipleLocalDates,
  type BucketMeta,
} from './windowing';

export type SortColumn = 'name' | 'turns' | 'tokens' | 'cost' | 'speed' | 'share' | 'last';
export type SortDirection = 'asc' | 'desc';

function Info({ message, label }: { message: string; label?: string | undefined }) {
  return <ErrorMark className="pd-info" kind="unavailable" message={message} label={label ?? message} announce={false} />;
}

function unpricedDeviceReason(dev: ModelDeviceBreakdown, t: ReturnType<typeof useI18n>['t']): string | null {
  const parts: string[] = [];
  if (dev.unpricedReasons.includes('noCatalog')) parts.push(t('desktopDevices.priceReasonNoCatalog'));
  if (dev.unpricedReasons.includes('unknownModel')) parts.push(t('desktopDevices.priceReasonUnknownModel'));
  if (dev.unpricedReasons.includes('partialUsage') || dev.incompleteUsage) parts.push(t('desktopDevices.priceReasonPartialUsage'));
  if (!parts.length) {
    if (dev.needsUpdate) parts.push(t('desktopDevices.priceReasonOlderDevice'));
    else if (dev.unpricedTokens > 0 || (dev.costUsd == null && dev.tokens > 0)) parts.push(t('desktopDevices.priceReasonUnknownModel'));
  }
  return parts.length ? parts.join(' · ') : null;
}

export function PriceCoverageInfo({
  row,
  devices,
  onOpenUpdateAll,
}: {
  row: UsageRow;
  devices?: readonly ModelDeviceBreakdown[] | undefined;
  onOpenUpdateAll?: (() => void) | undefined;
}) {
  const { t } = useI18n();
  const offending = (devices ?? []).filter(
    d => d.unpricedTokens > 0 || d.partial || d.incompleteUsage || (d.costUsd == null && d.tokens > 0),
  );
  const sep = t('desktopDevices.listSeparator');
  const unpricedSum = row.unpricedTokens || offending.reduce((sum, d) => sum + (d.unpricedTokens > 0 ? d.unpricedTokens : (d.costUsd == null ? d.tokens : 0)), 0);

  let message: string;
  if (offending.length > 0) {
    const names = offending.map(d => d.deviceName).join(sep);
    message = unpricedSum > 0
      ? t('desktopDevices.priceCoverageDevicesSummary', { tokens: compact(unpricedSum), devices: names })
      : t('desktopDevices.pricePartialDevicesSummary', { devices: names });
  } else {
    message = row.costUsd == null
      ? t('desktopDevices.priceUnknown')
      : row.unpricedTokens
        ? t('desktopDevices.priceCoverage', { tokens: exact(row.unpricedTokens) })
        : t('desktopDevices.unpricedUnknown');
  }

  return (
    <ErrorMark
      className="pd-info"
      kind="unavailable"
      message={message}
      label={message}
      announce={false}
      secondaryAction={onOpenUpdateAll && offending.length > 0 ? { label: t('desktopDevices.updateAll'), onClick: onOpenUpdateAll } : undefined}
    >
      {offending.length > 0 ? (
        <div className="pd-unpriced-popover" data-testid="price-coverage-details">
          <p className="pd-unpriced-hint">{t('desktopDevices.priceFixHintUpdate')}</p>
          <ul className="pd-unpriced-device-list">
            {offending.map(dev => {
              const devUnpriced = dev.unpricedTokens > 0 ? dev.unpricedTokens : (dev.costUsd == null ? dev.tokens : 0);
              const reason = unpricedDeviceReason(dev, t);
              return (
                <li key={dev.deviceId} className="pd-unpriced-device-row">
                  <span className="pd-unpriced-device-main">
                    <strong className="pd-unpriced-device-name">{dev.deviceName}</strong>
                    <span className="pd-unpriced-device-meta">
                      {devUnpriced > 0 ? t('desktopDevices.priceUnpricedTokensInline', { tokens: compact(devUnpriced) }) : null}
                      {devUnpriced > 0 && reason ? ' · ' : null}
                      {reason}
                    </span>
                  </span>
                  <Link className="pd-fleet-update-link" to={deviceSettingsHref(dev.deviceId, 'device')}>
                    {t('desktopDevices.updateDeviceLink')} →
                  </Link>
                </li>
              );
            })}
          </ul>
        </div>
      ) : null}
    </ErrorMark>
  );
}

function formatTtft(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(1)} s`;
}

export function CompositionBar({ row, compactBar = false }: { row: UsageValues; compactBar?: boolean }) {
  const { t } = useI18n();
  const seg = compositionSegments(row);
  if (seg.total <= 0) {
    return <span className={`pd-comp-bar${compactBar ? ' is-compact' : ''}`} aria-label={t('desktopDevices.unknownUsage')} />;
  }
  const pct = (v: number) => `${(v / seg.total) * 100}%`;
  const hit = cacheHitRate(row.cachedTokens, row.inputTokens);
  const detail = `${t('desktopDevices.compUncachedInput')} ${exact(seg.uncachedInput)} · ${t('desktopDevices.compCacheRead')} ${exact(seg.cacheRead)}${hit != null ? ` (${formatPercent(hit)})` : ''} · ${t('desktopDevices.compCacheWrite')} ${exact(seg.cacheWrite)} · ${t('desktopDevices.compOutput')} ${exact(seg.output)} · ${t('desktopDevices.compReasoning')} ${exact(seg.reasoning)}`;
  return (
    <span className="pd-comp-cell" title={detail}>
      <span className={`pd-comp-bar${compactBar ? ' is-compact' : ''}`} role="img" aria-label={detail}>
        {seg.uncachedInput > 0 ? <i className="pd-comp-input" style={{ width: pct(seg.uncachedInput) }} /> : null}
        {seg.cacheRead > 0 ? <i className="pd-comp-cache-read" style={{ width: pct(seg.cacheRead) }} /> : null}
        {seg.cacheWrite > 0 ? <i className="pd-comp-cache-write" style={{ width: pct(seg.cacheWrite) }} /> : null}
        {seg.output > 0 ? <i className="pd-comp-output" style={{ width: pct(seg.output) }} /> : null}
        {seg.reasoning > 0 ? <i className="pd-comp-reasoning" style={{ width: pct(seg.reasoning) }} /> : null}
      </span>
    </span>
  );
}

export function CompositionLegend({ showHint = true }: { showHint?: boolean }) {
  const { t } = useI18n();
  return (
    <div className="pd-comp-legend">
      <span><i className="pd-comp-input" />{t('desktopDevices.compUncachedInput')}</span>
      <span><i className="pd-comp-cache-read" />{t('desktopDevices.compCacheRead')}</span>
      <span><i className="pd-comp-cache-write" />{t('desktopDevices.compCacheWrite')}</span>
      <span><i className="pd-comp-output" />{t('desktopDevices.compOutput')}</span>
      <span><i className="pd-comp-reasoning" />{t('desktopDevices.compReasoning')}</span>
      {showHint ? <span className="pd-comp-hint">{t('desktopDevices.tableHint')}</span> : null}
    </div>
  );
}

function ThreadModelChips({ models, usageColor }: { models: readonly ThreadModelUsage[]; usageColor: (id: string) => string }) {
  if (!models.length) return null;
  const totalTok = models.reduce((sum, m) => sum + m.tokens, 0);
  const shown = models.slice(0, 3);
  const extra = models.length - shown.length;
  const tip = models
    .map(m => `${modelLabel(m.model)}: ${compact(m.tokens)}${totalTok > 0 ? ` (${formatPercent(m.tokens / totalTok)})` : ''} · ${exact(m.turns)}`)
    .join('\n');
  return (
    <span className="pd-thread-models" title={tip}>
      {shown.map(m => {
        const full = modelLabel(m.model);
        const share = totalTok > 0 ? ` (${formatPercent(m.tokens / totalTok)})` : '';
        return (
          <span key={m.model} className="pd-model-chip" title={`${full}: ${compact(m.tokens)}${share}`}>
            <i style={{ background: usageColor(m.model) }} />
            <span>{shortModelLabel(m.model)}</span>
          </span>
        );
      })}
      {extra > 0 ? <span className="pd-model-chip is-more" title={tip}>+{extra}</span> : null}
    </span>
  );
}

function ThreadDetailCard({
  node,
  buckets,
  granularity,
  timeZone,
  metric,
  usageColor,
  onClose,
}: {
  node: ThreadTreeNode;
  buckets: readonly BucketMeta[];
  granularity: SeriesGranularity;
  timeZone: string;
  metric: UsageMetric;
  usageColor: (id: string) => string;
  onClose(): void;
}) {
  const { t, formatNumber } = useI18n();
  const seg = compositionSegments(node.total);
  const hit = cacheHitRate(node.total.cachedTokens, node.total.inputTokens);
  const seriesByKey = new Map(node.series.map(pt => [pt.key, pt]));
  const metaList: readonly BucketMeta[] = buckets.length ? buckets : node.series.map(pt => ({ key: pt.key }));
  const multiDay = spansMultipleLocalDates(metaList, timeZone);
  const values = metaList.map(b => {
    const pt = seriesByKey.get(b.key);
    return pt ? (metric === 'tokens' ? pt.tokens : pt.costUsd ?? 0) : 0;
  });
  const maxVal = Math.max(1, ...values);
  const totalModelTokens = node.models.reduce((sum, m) => sum + m.tokens, 0);
  const exactCost = node.total.costUsd == null
    ? '—'
    : `${node.total.unpricedTokens || node.total.partial ? '≥ ' : ''}$${formatNumber(node.total.costUsd, { maximumSignificantDigits: 12 })}`;

  return (
    <div className="pd-thread-detail" data-testid="thread-detail-card">
      <header className="pd-thread-detail-head">
        <div className="pd-thread-detail-title">
          <strong>{node.title}</strong>
          {!node.deleted && !node.isOthers ? (
            <Link className="pd-thread-open-link" to={threadHref(node.threadId, node.deviceId)}>
              {t('desktopDevices.openThread')}<ArrowUpRight size={12} aria-hidden />
            </Link>
          ) : null}
        </div>
        <button type="button" className="pd-icon-button" aria-label={t('desktopDevices.closeDetails')} onClick={onClose}>
          <X size={14} aria-hidden />
        </button>
      </header>
      <div className="pd-thread-detail-metrics">
        <div><span>{t('desktopDevices.turnsColumn')}</span><b>{exact(node.total.turns)}</b></div>
        <div><span>{t('desktopDevices.tokens')}</span><b title={exact(node.total.tokens)}>{compact(node.total.tokens)}</b></div>
        <div><span>{t('desktopDevices.cost')}</span><b title={exactCost}>{costLabel(node.total)}</b></div>
        <div><span>{t('desktopDevices.cacheHitRate')}</span><b>{formatPercent(hit)}</b></div>
        <div><span>{t('desktopDevices.compUncachedInput')}</span><b>{compact(seg.uncachedInput)}</b></div>
        <div><span>{t('desktopDevices.compCacheRead')}</span><b>{compact(seg.cacheRead)}</b></div>
        <div><span>{t('desktopDevices.compCacheWrite')}</span><b>{compact(seg.cacheWrite)}</b></div>
        <div><span>{t('desktopDevices.compOutput')}</span><b>{compact(seg.output)}</b></div>
        {seg.reasoning > 0 ? <div><span>{t('desktopDevices.compReasoning')}</span><b>{compact(seg.reasoning)}</b></div> : null}
      </div>
      <div className="pd-thread-detail-grid">
        {metaList.length > 0 ? (
          <div className="pd-thread-detail-chart">
            <span className="pd-detail-subhead">{t('desktopDevices.byTimeBucket')}</span>
            <div className="pd-mini-bars" role="img" aria-label={t('desktopDevices.byTimeBucket')}>
              {metaList.map((bucket, index) => {
                const v = values[index]!;
                const h = v > 0 ? Math.max(8, Math.round((v / maxVal) * 100)) : 0;
                const label = `${formatBucketFullLabel(bucket, granularity, timeZone, t, { multiDay })}: ${metric === 'tokens' ? exact(v) : money(v)}`;
                return (
                  <span key={bucket.key} className={`pd-mini-bar-col${bucket.partial ? ' is-partial' : ''}`} title={label}>
                    <i style={{ height: `${h}%` }} />
                  </span>
                );
              })}
            </div>
            <div className="pd-mini-bars-axis">
              <span>{formatBucketTick(metaList[0]!, 0, metaList, granularity, timeZone, t)}</span>
              {metaList.length > 2 ? (
                <span>{formatBucketTick(metaList[Math.floor(metaList.length / 2)]!, Math.floor(metaList.length / 2), metaList, granularity, timeZone, t)}</span>
              ) : null}
              {metaList.length > 1 ? (
                <span>{formatBucketTick(metaList[metaList.length - 1]!, metaList.length - 1, metaList, granularity, timeZone, t)}</span>
              ) : null}
            </div>
          </div>
        ) : null}
        {node.models.length > 0 ? (
          <div className="pd-thread-detail-models">
            <span className="pd-detail-subhead">{t('desktopDevices.modelsUsed')}</span>
            <ul>
              {node.models.map(m => (
                <li key={m.model}>
                  <i style={{ background: usageColor(m.model) }} />
                  <span className="pd-detail-model-name"><MiddleName name={modelLabel(m.model)} /></span>
                  <span className="pd-detail-model-meta">{exact(m.turns)} · {compact(m.tokens)} · {totalModelTokens > 0 ? formatPercent(m.tokens / totalModelTokens) : '—'}</span>
                </li>
              ))}
            </ul>
          </div>
        ) : null}
      </div>
    </div>
  );
}

function RowDetailInline({ row, shareText }: { row: UsageRow; shareText: string }) {
  const { t } = useI18n();
  const seg = compositionSegments(row);
  const hit = cacheHitRate(row.cachedTokens, row.inputTokens);
  return (
    <div className="pd-row-inline-detail">
      <span>{t('desktopDevices.turnsColumn')}: <b>{exact(row.turns)}</b></span>
      <span>{t('desktopDevices.cost')}: <b>{costLabel(row)}</b></span>
      <span>{t('desktopDevices.share')}: <b>{shareText}</b></span>
      <span>{t('desktopDevices.cacheHitRate')}: <b>{formatPercent(hit)}</b></span>
      <span>{t('desktopDevices.compUncachedInput')}: <b>{compact(seg.uncachedInput)}</b></span>
      <span>{t('desktopDevices.compCacheRead')}: <b>{compact(seg.cacheRead)}</b></span>
      <span>{t('desktopDevices.compCacheWrite')}: <b>{compact(seg.cacheWrite)}</b></span>
      <span>{t('desktopDevices.compOutput')}: <b>{compact(seg.output)}</b></span>
      {seg.reasoning > 0 ? <span>{t('desktopDevices.compReasoning')}: <b>{compact(seg.reasoning)}</b></span> : null}
      {row.lastActivityAt ? <span>{t('desktopDevices.lastActivityColumn')}: <b>{age(row.lastActivityAt)}</b></span> : null}
    </div>
  );
}

function ModelRowDetail({
  row,
  eff,
  deviceBreakdown,
  deviceColor,
  shareText,
  onOpenUpdateAll,
}: {
  row: UsageRow;
  eff: MergedEfficiencyRow | undefined;
  deviceBreakdown?: readonly ModelDeviceBreakdown[] | undefined;
  deviceColor: (id: string) => string;
  shareText: string;
  onOpenUpdateAll?: (() => void) | undefined;
}) {
  const { t } = useI18n();
  const seg = compositionSegments(row);
  const hit = cacheHitRate(row.cachedTokens, row.inputTokens);
  const devices = deviceBreakdown ?? [];

  const exclusionParts: string[] = [];
  if (eff?.hasExclusionBreakdown) {
    if (eff.excludedSubagentTurns > 0) exclusionParts.push(t('desktopDevices.speedExcludedSubagent', { count: exact(eff.excludedSubagentTurns) }));
    if (eff.excludedToolOrEmptyTurns > 0) exclusionParts.push(t('desktopDevices.speedExcludedTools', { count: exact(eff.excludedToolOrEmptyTurns) }));
    if (eff.excludedUntrustedTurns > 0) exclusionParts.push(t('desktopDevices.speedExcludedUntrusted', { count: exact(eff.excludedUntrustedTurns) }));
    if (eff.excludedNoSampleTurns > 0) exclusionParts.push(t('desktopDevices.speedExcludedNoSample', { count: exact(eff.excludedNoSampleTurns) }));
  }

  const measuredParts: string[] = [];
  if (eff) {
    if (eff.totalDevices > 1) {
      measuredParts.push(t('desktopDevices.speedDevicesLabel', { measured: exact(eff.measuredDevices), total: exact(eff.totalDevices) }));
    }
    measuredParts.push(t('desktopDevices.speedMeasuredSummary', { turns: exact(eff.speedTurns) }));
    if (eff.llmRequests > 0) measuredParts.push(t('desktopDevices.speedMeasuredRequests', { requests: exact(eff.llmRequests) }));
  }
  const excludedCount = eff ? Math.max(eff.excludedTurns, Math.max(0, row.turns - eff.speedTurns)) : 0;

  return (
    <div className="pd-model-detail" data-testid={`model-detail-${row.id}`}>
      <div className="pd-model-detail-section">
        <span className="pd-detail-subhead">{t('desktopDevices.speedDetailsHeading')}</span>
        {eff ? (
          <>
            <dl className="pd-model-detail-grid">
              <div>
                <dt>{t('desktopDevices.combinedOutputSpeed')}</dt>
                <dd>
                  <b>{eff.combinedSpeedTokPerSec != null ? t('desktopDevices.tokPerSec', { value: Math.round(eff.combinedSpeedTokPerSec) }) : '—'}</b>
                  {eff.speedTurns > 0 && eff.combinedSpeedTokPerSec != null ? (
                    <small>{t('desktopDevices.speedOutputTokensLabel')}: {compact(eff.speedOutputTokens)} · {duration(eff.speedOutputTimeMs)}</small>
                  ) : (
                    <small>{t('desktopDevices.insufficientSpeedSamples')}</small>
                  )}
                </dd>
              </div>
              <div>
                <dt>{t('desktopDevices.firstTokenTime')}</dt>
                <dd>
                  <b>{eff.avgFirstTokenMs != null ? formatTtft(eff.avgFirstTokenMs) : '—'}</b>
                  {eff.firstTokenRequests > 0 ? (
                    <small>{t('desktopDevices.ttftSampleDetail', { requests: exact(eff.firstTokenRequests) })}</small>
                  ) : (
                    <small>{t('desktopDevices.notRecorded')}</small>
                  )}
                </dd>
              </div>
              <div>
                <dt>{t('desktopDevices.prefillSpeed')}</dt>
                <dd>
                  <b>{eff.prefillSpeedTokPerSec != null ? t('desktopDevices.tokPerSec', { value: Math.round(eff.prefillSpeedTokPerSec) }) : '—'}</b>
                  {eff.prefillTokens > 0 && eff.prefillSpeedTokPerSec != null ? (
                    <small>{compact(eff.prefillTokens)} tokens</small>
                  ) : (
                    <small>{t('desktopDevices.notRecorded')}</small>
                  )}
                </dd>
              </div>
              <div>
                <dt>{t('desktopDevices.decodeSpeed')}</dt>
                <dd>
                  <b>{eff.decodeSpeedTokPerSec != null ? t('desktopDevices.tokPerSec', { value: Math.round(eff.decodeSpeedTokPerSec) }) : '—'}</b>
                  {eff.decodeTokens > 0 && eff.decodeSpeedTokPerSec != null ? (
                    <small>{compact(eff.decodeTokens)} tokens</small>
                  ) : (
                    <small>{t('desktopDevices.notRecorded')}</small>
                  )}
                </dd>
              </div>
              <div>
                <dt>{t('desktopDevices.successRate')}</dt>
                <dd>
                  <b>{formatPercent(eff.successRate)}</b>
                  <small>{t('desktopDevices.turnOutcomes', { completed: exact(eff.completed), failed: exact(eff.failed), interrupted: exact(eff.interrupted) })}</small>
                </dd>
              </div>
              <div>
                <dt>{t('desktopDevices.avgTurn')}</dt>
                <dd>
                  <b>{duration(eff.avgDurationMs)}</b>
                  {eff.p50DurationMs != null ? (
                    <small>{t('desktopDevices.medianDuration', { duration: duration(eff.p50DurationMs) })}</small>
                  ) : null}
                </dd>
              </div>
            </dl>
            <div className="pd-model-detail-meta">
              <div className="pd-model-detail-line">
                <span className="pd-model-detail-key">{t('desktopDevices.speedSamplesHeading')}</span>
                <span>
                  {measuredParts.join(' · ')}
                  {excludedCount > 0 ? (
                    <>
                      {' · '}
                      {t('desktopDevices.speedExcludedSummary', { turns: exact(excludedCount) })}
                      {exclusionParts.length > 0 ? ` (${exclusionParts.join(' · ')})` : ''}
                    </>
                  ) : null}
                  {eff.burstRequests > 0 ? ` · ${t('desktopDevices.speedBurstExcluded', { count: exact(eff.burstRequests) })}` : ''}
                  {eff.subagentOutputTokens > 0 ? ` · ${t('desktopDevices.speedSubagentTokensExcluded', { tokens: compact(eff.subagentOutputTokens) })}` : ''}
                </span>
              </div>
              <div className="pd-model-detail-line">
                <span className="pd-model-detail-key">{t('desktopDevices.speedMethodLabel')}</span>
                <span>{t('desktopDevices.speedMethodParentStreamed')}</span>
              </div>
            </div>
          </>
        ) : (
          <p className="pd-row-empty">
            {devices.some(d => !d.hasEfficiency)
              ? t('desktopDevices.speedNoDeviceSamplesOlder', { turns: exact(row.turns), devices: exact(Math.max(1, devices.length)) })
              : t('desktopDevices.insufficientSpeedSamples')}
          </p>
        )}
      </div>

      {devices.length > 1 ? (
        <div className="pd-model-detail-section" data-testid="model-device-split">
          <div className="pd-model-device-head">
            <span className="pd-detail-subhead">{t('desktopDevices.byDeviceHeading')}</span>
            <span className="pd-model-device-count">{t('desktopDevices.byDeviceCount', { count: devices.length })}</span>
          </div>
          <table className="pd-model-device-table" aria-label={`${row.label} · ${t('desktopDevices.byDeviceHeading')}`}>
            <thead>
              <tr>
                <th scope="col">{t('desktopDevices.device')}</th>
                <th scope="col">{t('desktopDevices.turnsColumn')}</th>
                <th scope="col">{t('desktopDevices.tokens')}</th>
                <th scope="col">{t('desktopDevices.cost')}</th>
                <th scope="col">{t('desktopDevices.outputSpeed')}</th>
              </tr>
            </thead>
            <tbody>
              {devices.map(dev => {
                const devSpeedText = dev.combinedSpeedTokPerSec != null
                  ? t('desktopDevices.tokPerSec', { value: Math.round(dev.combinedSpeedTokPerSec) })
                  : '—';
                const devSpeedTip = dev.combinedSpeedTokPerSec != null
                  ? t('desktopDevices.speedDeviceRowMeasured', { measuredTurns: exact(dev.speedTurns), totalTurns: exact(dev.turns) })
                  : !dev.hasEfficiency
                    ? t('desktopDevices.speedDeviceRowOlder')
                    : t('desktopDevices.speedDeviceRowNone');
                const devRow: UsageRow = {
                  id: dev.deviceId,
                  label: dev.deviceName,
                  turns: dev.turns,
                  tokens: dev.tokens,
                  costUsd: dev.costUsd,
                  unpricedTokens: dev.unpricedTokens,
                  partial: dev.partial,
                };
                const showDevCostInfo = dev.costUsd == null || dev.unpricedTokens > 0 || dev.partial;
                const showUpdateLink = dev.needsUpdate || dev.unpricedTokens > 0 || !dev.hasEfficiency;
                return (
                  <tr key={dev.deviceId} data-model-device={dev.deviceId}>
                    <th scope="row">
                      <span className="pd-model-device-name">
                        <i className="pd-swatch-dot" style={{ background: deviceColor(dev.deviceId) }} />
                        <Link className="pd-thread-title-link" to={devicePageHref(dev.deviceId)} title={dev.deviceName}>
                          <span className="pd-thread-title-text">{dev.deviceName}</span>
                        </Link>
                        {showUpdateLink ? (
                          <Link className="pd-fleet-update-link" to={deviceSettingsHref(dev.deviceId, 'device')}>
                            {t('desktopDevices.updateDeviceLink')} →
                          </Link>
                        ) : null}
                      </span>
                    </th>
                    <td data-label={t('desktopDevices.turnsColumn')} title={exact(dev.turns)}>{compact(dev.turns)}</td>
                    <td data-label={t('desktopDevices.tokens')} title={exact(dev.tokens)}>{compact(dev.tokens)}</td>
                    <td data-label={t('desktopDevices.cost')}>
                      <span className="pd-usage-number">
                        <span>{costLabel(dev)}</span>
                        <span>{showDevCostInfo ? <PriceCoverageInfo row={devRow} devices={[dev]} onOpenUpdateAll={onOpenUpdateAll} /> : null}</span>
                      </span>
                    </td>
                    <td data-label={t('desktopDevices.outputSpeed')} title={devSpeedTip}>
                      {devSpeedText}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : null}

      <div className="pd-model-detail-section">
        <span className="pd-detail-subhead">{t('desktopDevices.tokenDetailsHeading')}</span>
        <div className="pd-row-inline-detail is-embedded">
          <span>{t('desktopDevices.turnsColumn')}: <b>{exact(row.turns)}</b></span>
          <span>{t('desktopDevices.cost')}: <b>{costLabel(row)}</b></span>
          <span>{t('desktopDevices.share')}: <b>{shareText}</b></span>
          <span>{t('desktopDevices.cacheHitRate')}: <b>{formatPercent(hit)}</b></span>
          <span>{t('desktopDevices.compUncachedInput')}: <b>{compact(seg.uncachedInput)}</b></span>
          <span>{t('desktopDevices.compCacheRead')}: <b>{compact(seg.cacheRead)}</b></span>
          <span>{t('desktopDevices.compCacheWrite')}: <b>{compact(seg.cacheWrite)}</b></span>
          <span>{t('desktopDevices.compOutput')}: <b>{compact(seg.output)}</b></span>
          {seg.reasoning > 0 ? <span>{t('desktopDevices.compReasoning')}: <b>{compact(seg.reasoning)}</b></span> : null}
          {row.lastActivityAt ? <span>{t('desktopDevices.lastActivityColumn')}: <b>{age(row.lastActivityAt)}</b></span> : null}
        </div>
      </div>
    </div>
  );
}

export interface UsageBreakdownProps {
  dimension: BreakdownDimension;
  onDimension(value: BreakdownDimension): void;
  viewMode: 'table' | 'map';
  onViewMode(value: 'table' | 'map'): void;
  showMapToggle?: boolean;
  metric: UsageMetric;
  range: StatsRange;
  models: UsageRow[];
  efficiencyByModel?: ReadonlyMap<string, MergedEfficiencyRow>;
  modelDevicesByModel?: ReadonlyMap<string, readonly ModelDeviceBreakdown[]>;
  accountUnpricedDevices?: readonly ModelDeviceBreakdown[];
  onOpenUpdateAll?: (() => void) | undefined;
  totalSpeedTokPerSec?: number | null;
  threads: ThreadTreeNode[];
  workspaces: UsageRow[];
  devices: UsageRow[];
  agents: UsageRow[];
  families: UsageRow[];
  originRows: UsageRow[];
  total: UsageRow;
  partial: boolean;
  origins: Record<TurnOrigin, number>;
  multiDevice: boolean;
  unsupportedNotice: { allUnsupported: boolean; supportedCount: number; unsupportedDevices: string[] };
  bucketKeys: readonly string[];
  buckets?: readonly BucketMeta[];
  granularity: SeriesGranularity;
  timeZone?: string;
  refreshing?: boolean;
  onShowAll?(): void;
  renderMap?(data: { rows: UsageRow[]; threads: ThreadTreeNode[]; totalMetric: number }): ReactNode;
}

const DIMENSIONS: readonly BreakdownDimension[] = ['model', 'thread', 'workspace', 'device', 'agent', 'family', 'origin'];

function dimensionLabelKey(dim: BreakdownDimension) {
  switch (dim) {
    case 'model': return 'desktopDevices.model' as const;
    case 'thread': return 'desktopDevices.groupThread' as const;
    case 'workspace': return 'desktopDevices.workspace' as const;
    case 'device': return 'desktopDevices.device' as const;
    case 'agent': return 'desktopDevices.groupAgent' as const;
    case 'family': return 'desktopDevices.groupFamily' as const;
    case 'origin': return 'desktopDevices.groupOrigin' as const;
  }
}

export function UsageBreakdown({
  dimension,
  onDimension,
  viewMode,
  onViewMode,
  showMapToggle = true,
  metric,
  range,
  models,
  efficiencyByModel,
  modelDevicesByModel,
  accountUnpricedDevices,
  onOpenUpdateAll,
  totalSpeedTokPerSec = null,
  threads,
  workspaces,
  devices,
  agents,
  families,
  originRows,
  total,
  partial,
  origins,
  multiDevice,
  unsupportedNotice,
  bucketKeys,
  buckets,
  granularity,
  timeZone = 'UTC',
  refreshing = false,
  onShowAll,
  renderMap,
}: UsageBreakdownProps) {
  const { t, formatNumber } = useI18n();
  const { deviceColor, usageColor, familyColor, originColor, agentColor, workspaceColor } = useUsageColors(
    devices.map(d => d.id),
    models.map(m => m.id),
    agents.map(a => a.id),
    workspaces.map(w => w.id),
  );
  const tableRef = useRef<HTMLDivElement | null>(null);
  const [search, setSearch] = useState('');
  const [sortCol, setSortCol] = useState<SortColumn | null>(null);
  const [sortDir, setSortDir] = useState<SortDirection>('desc');
  const [expandedThreads, setExpandedThreads] = useState<Set<string>>(new Set());
  const [detailKey, setDetailKey] = useState<string | null>(null);
  const anchor = useRef<{ element: HTMLElement; top: number } | null>(null);

  useAgentArt(tableRef, [dimension, threads, agents, expandedThreads, search]);

  useLayoutEffect(() => {
    if (anchor.current) {
      const { element, top } = anchor.current;
      let parent = element.parentElement;
      while (parent && parent.scrollHeight <= parent.clientHeight) parent = parent.parentElement;
      const delta = element.getBoundingClientRect().top - top;
      if (delta) {
        if (parent) parent.scrollTop += delta;
        else window.scrollBy(0, delta);
      }
      anchor.current = null;
    }
  }, [expandedThreads]);

  const isModelDim = dimension === 'model';
  const effectiveSortCol: SortColumn = sortCol && (sortCol !== 'speed' || isModelDim)
    ? sortCol
    : metric === 'cost'
      ? 'cost'
      : 'tokens';
  const activeSortCol: SortColumn = effectiveSortCol;
  const activeSortDir: SortDirection = sortCol && (sortCol !== 'speed' || isModelDim) ? sortDir : 'desc';

  const toggleSort = (col: SortColumn) => {
    if (activeSortCol === col && sortCol !== null) {
      setSortDir(prev => (prev === 'desc' ? 'asc' : 'desc'));
    } else {
      setSortCol(col);
      setSortDir(col === 'name' ? 'asc' : 'desc');
    }
  };

  const swatchColor = (dim: BreakdownDimension, id: string, thread?: ThreadTreeNode): string => {
    if (dim === 'model') return usageColor(id);
    if (dim === 'family') return familyColor(id as ModelFamily);
    if (dim === 'device') return deviceColor(id);
    if (dim === 'origin') return originColor(id as TurnOrigin);
    if (dim === 'agent') return agentColor(id);
    if (dim === 'workspace') return workspaceColor(id);
    if (thread?.models[0]) return usageColor(thread.models[0].model);
    return 'var(--usage-other)';
  };

  const query = search.trim().toLowerCase();

  const flatRows: UsageRow[] = useMemo(() => {
    const raw = dimension === 'model'
      ? models
      : dimension === 'workspace'
        ? workspaces
        : dimension === 'device'
          ? devices.filter(d => !d.unknown)
          : dimension === 'agent'
            ? agents
            : dimension === 'family'
              ? families
              : dimension === 'origin'
                ? originRows
                : [];
    const filtered = query
      ? raw.filter(r => r.label.toLowerCase().includes(query) || (r.deviceName?.toLowerCase().includes(query) ?? false) || r.id.toLowerCase().includes(query))
      : raw;
    const sorted = [...filtered].sort((a, b) => {
      let cmp = 0;
      switch (activeSortCol) {
        case 'name': cmp = a.label.localeCompare(b.label); break;
        case 'turns': cmp = a.turns - b.turns; break;
        case 'tokens': cmp = a.tokens - b.tokens; break;
        case 'cost': cmp = (a.costUsd ?? -1) - (b.costUsd ?? -1); break;
        case 'speed': {
          const sa = efficiencyByModel?.get(a.id)?.combinedSpeedTokPerSec ?? -1;
          const sb = efficiencyByModel?.get(b.id)?.combinedSpeedTokPerSec ?? -1;
          cmp = sa - sb;
          break;
        }
        case 'share': cmp = metricValue(a, metric) - metricValue(b, metric); break;
        case 'last': cmp = (a.lastActivityAt ?? '').localeCompare(b.lastActivityAt ?? ''); break;
      }
      return (activeSortDir === 'desc' ? -cmp : cmp) || a.label.localeCompare(b.label);
    });
    return sorted;
  }, [activeSortCol, activeSortDir, agents, devices, dimension, efficiencyByModel, families, metric, models, originRows, query, workspaces]);

  const filteredThreads: ThreadTreeNode[] = useMemo(() => {
    if (dimension !== 'thread') return [];
    const matchesNode = (node: ThreadTreeNode): boolean => {
      if (!query) return true;
      if (
        node.title.toLowerCase().includes(query)
        || node.deviceName.toLowerCase().includes(query)
        || (node.workspaceLabel?.toLowerCase().includes(query) ?? false)
        || node.models.some(m => m.model.toLowerCase().includes(query))
      ) return true;
      return node.children.some(matchesNode);
    };
    const list = threads.filter(matchesNode);
    return [...list].sort((a, b) => {
      if (Boolean(a.isOthers) !== Boolean(b.isOthers)) return a.isOthers ? 1 : -1;
      if (Boolean(a.deleted) !== Boolean(b.deleted)) return a.deleted ? 1 : -1;
      let cmp = 0;
      switch (activeSortCol) {
        case 'name': cmp = a.title.localeCompare(b.title); break;
        case 'turns': cmp = a.total.turns - b.total.turns; break;
        case 'tokens': cmp = a.total.tokens - b.total.tokens; break;
        case 'cost': cmp = (a.total.costUsd ?? -1) - (b.total.costUsd ?? -1); break;
        case 'speed': cmp = 0; break;
        case 'share': cmp = metricValue(a.total, metric) - metricValue(b.total, metric); break;
        case 'last': cmp = (a.lastActivityAt ?? '').localeCompare(b.lastActivityAt ?? ''); break;
      }
      return (activeSortDir === 'desc' ? -cmp : cmp) || a.title.localeCompare(b.title);
    });
  }, [activeSortCol, activeSortDir, dimension, metric, query, threads]);

  // Donut follows the active dimension and shares legend highlight/toggle state.
  const donutItems = useMemo(() => {
    if (dimension === 'thread') {
      return filteredThreads.map(node => ({
        id: node.key,
        label: node.title,
        row: node.total,
        color: swatchColor('thread', node.key, node),
      }));
    }
    return flatRows.map(row => ({
      id: row.id,
      label: row.label,
      row,
      color: swatchColor(dimension, row.id),
    }));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dimension, filteredThreads, flatRows, deviceColor, usageColor, familyColor, originColor, agentColor, workspaceColor]);

  const donutIds = useMemo(() => donutItems.map(i => i.id), [donutItems]);
  const donutState = useChartSeriesState(`breakdown-donut-${dimension}`, donutIds);
  const visibleDonutItems = useMemo(
    () => donutItems.filter(item => !donutState.isHidden(item.id)),
    [donutItems, donutState],
  );
  const dimTotalMetric = donutItems.reduce((sum, item) => sum + metricValue(item.row, metric), 0);
  const visibleDonutMetric = visibleDonutItems.reduce((sum, item) => sum + metricValue(item.row, metric), 0);
  const focusedItem = donutItems.find(item => item.id === donutState.highlightedId);
  const exactCost = (row: UsageRow) => row.costUsd == null ? '—' : `${row.unpricedTokens || row.partial ? '≥ ' : ''}$${formatNumber(row.costUsd, { maximumSignificantDigits: 12 })}`;
  const breakdownInfo = (row: UsageRow) => row.tokenUnknown && !row.tokens ? t('desktopDevices.unknownUsage') : t('desktopDevices.usageBreakdown', { input: row.inputTokens == null ? '—' : exact(row.inputTokens), read: row.cachedTokens == null ? '—' : exact(row.cachedTokens), write: row.cacheWriteTokens == null ? '—' : exact(row.cacheWriteTokens), output: row.outputTokens == null ? '—' : exact(row.outputTokens), reasoning: row.reasoningTokens == null ? '—' : exact(row.reasoningTokens) });
  const originHint = t('desktopDevices.turnOrigins', Object.fromEntries(Object.entries(origins).map(([key, count]) => [key, exact(count)])));
  const totalValueText = donutState.hiddenCount > 0
    ? (metric === 'tokens' ? compact(visibleDonutMetric) : money(visibleDonutMetric))
    : (total.unknown || (metric === 'tokens' && total.tokenUnknown && !total.tokens) ? '—' : metric === 'tokens' ? compact(total.tokens) : costLabel(total));
  const emptyDonutNote = donutState.allHidden
    ? t('desktopDevices.allSeriesHidden')
    : visibleDonutMetric
      ? null
      : metric === 'cost' && total.costUsd == null
        ? t('desktopDevices.priceUnknown')
        : total.tokenUnknown
          ? t('desktopDevices.unknownUsage')
          : !donutItems.length
            ? t('desktopDevices.noModels')
            : null;

  const donutLegendItems: ChartLegendItem[] = useMemo(
    () => [...donutItems]
      .sort((a, b) => metricValue(b.row, metric) - metricValue(a.row, metric) || a.label.localeCompare(b.label))
      .slice(0, MAX_PALETTE_SLOTS)
      .map(item => {
        const short = dimension === 'model' ? shortModelLabel(item.id) : item.label;
        return {
          id: item.id,
          label: short,
          color: item.color,
          ...(item.label !== short ? { detail: item.label } : {}),
          shape: 'dot' as const,
          truncate: true,
        };
      }),
    [donutItems, dimension, metric],
  );

  const usageNumber = (content: ReactNode, info?: ReactNode) => (
    <span className="pd-usage-number"><span>{content}</span><span>{info}</span></span>
  );

  const sortHeader = (col: SortColumn, label: string, className?: string) => (
    <th
      scope="col"
      className={className}
      aria-sort={activeSortCol === col ? (activeSortDir === 'desc' ? 'descending' : 'ascending') : 'none'}
    >
      <button type="button" className={`pd-sort-btn${activeSortCol === col ? ' is-active' : ''}`} onClick={() => toggleSort(col)}>
        <span>{label}</span>
        {activeSortCol === col ? <span className="pd-sort-arrow" aria-hidden>{activeSortDir === 'desc' ? '▾' : '▴'}</span> : null}
      </button>
    </th>
  );

  const colCount = isModelDim ? 8 : 7;

  const renderThreadNode = (node: ThreadTreeNode, depth: number): ReactNode => {
    const isExpanded = expandedThreads.has(node.key);
    const hasKids = node.children.length > 0;
    const rowData = depth === 0 || hasKids ? node.total : node.self;
    const shareText = dimTotalMetric && (metric !== 'cost' || rowData.costUsd != null)
      ? `${(metricValue(rowData, metric) / dimTotalMetric * 100).toFixed(1)}%`
      : '—';
    const isDetailOpen = detailKey === node.key;
    const isHighlighted = donutState.isHighlighted(node.key);
    const isDimmed = donutState.isDimmed(node.key);
    const toggleExpand = (event: React.MouseEvent<HTMLButtonElement>) => {
      event.stopPropagation();
      anchor.current = { element: event.currentTarget, top: event.currentTarget.getBoundingClientRect().top };
      setExpandedThreads(prev => {
        const next = new Set(prev);
        if (next.has(node.key)) next.delete(node.key);
        else next.add(node.key);
        return next;
      });
    };
    const toggleDetail = () => setDetailKey(prev => (prev === node.key ? null : node.key));
    const agentKey = themeAgentKey(node.agentId || node.provider);
    const metaParts: string[] = [];
    if (multiDevice && depth === 0 && !node.deleted && !node.isOthers) metaParts.push(node.deviceName);
    if (node.workspaceLabel && depth === 0) metaParts.push(node.workspaceLabel);

    return (
      <Fragment key={node.key}>
        <tr
          className={`pd-thread-row${depth > 0 ? ' is-child' : ''}${isDetailOpen ? ' is-selected' : ''}`}
          data-active={isHighlighted || isDetailOpen || undefined}
          data-dimmed={isDimmed || undefined}
          data-depth={depth}
          onMouseEnter={() => { if (!donutState.isHidden(node.key)) donutState.setHighlighted(node.key); }}
          onMouseLeave={() => donutState.setHighlighted(null)}
          onClick={toggleDetail}
          onKeyDown={event => {
            if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
              event.preventDefault();
              toggleDetail();
            }
          }}
          tabIndex={0}
        >
          <th scope="row" aria-label={node.title}>
            <div className="pd-thread-cell" style={depth > 0 ? { paddingLeft: `${depth * 20}px` } : undefined}>
              <div className="pd-thread-main-line">
                {hasKids ? (
                  <button
                    type="button"
                    className="pd-tree-chevron"
                    aria-expanded={isExpanded}
                    aria-label={isExpanded ? t('desktopDevices.collapseDelegates') : t('desktopDevices.expandDelegates')}
                    onClick={toggleExpand}
                  >
                    {isExpanded ? <ChevronDown size={12} aria-hidden /> : <ChevronRight size={12} aria-hidden />}
                  </button>
                ) : (
                  <span className="pd-tree-chevron-slot" aria-hidden />
                )}
                {agentKey ? <AgentChip agent={agentKey} /> : <i className="pd-swatch-dot" style={{ background: swatchColor('thread', node.key, node) }} />}
                {!node.deleted && !node.isOthers ? (
                  <Link
                    className="pd-thread-title-link"
                    to={threadHref(node.threadId, node.deviceId)}
                    onClick={event => event.stopPropagation()}
                    title={node.title}
                  >
                    <span className="pd-thread-title-text">{node.title}</span>
                  </Link>
                ) : (
                  <span className="pd-thread-title-muted">{node.title}</span>
                )}
                {node.descendantCount > 0 ? (
                  <span className="pd-delegate-badge">{t('desktopDevices.inclDelegates', { count: node.descendantCount })}</span>
                ) : null}
              </div>
              {(metaParts.length > 0 || node.models.length > 0) ? (
                <div className="pd-thread-sub-line">
                  {metaParts.length > 0 ? <span className="pd-thread-meta" title={metaParts.join(' · ')}>{metaParts.join(' · ')}</span> : null}
                  <ThreadModelChips models={depth > 0 && !hasKids ? node.selfModels : node.models} usageColor={usageColor} />
                </div>
              ) : null}
            </div>
          </th>
          <td className="pd-col-turns" data-label={t('desktopDevices.turnsColumn')}>{compact(rowData.turns)}</td>
          <td className="pd-col-tokens" data-label={t('desktopDevices.tokens')}>
            <div className="pd-tok-stack">
              {usageNumber(<span title={exact(rowData.tokens)}>{rowData.tokenUnknown && !rowData.tokens ? '—' : compact(rowData.tokens)}</span>, <Info message={breakdownInfo(rowData)} />)}
              {node.descendantCount > 0 && node.self.tokens > 0 ? (
                <span className="pd-self-sub">{t('desktopDevices.selfUsage', { value: compact(node.self.tokens) })}</span>
              ) : null}
            </div>
          </td>
          <td className="pd-col-comp" data-label={t('desktopDevices.compositionColumn')}>
            <CompositionBar row={rowData} />
          </td>
          <td className="pd-col-cost" data-label={t('desktopDevices.cost')} title={exactCost(rowData)}>
            {usageNumber(
              costLabel(rowData),
              rowData.costUsd == null || rowData.unpricedTokens || rowData.partial
                ? <PriceCoverageInfo row={rowData} devices={accountUnpricedDevices?.filter(d => d.deviceId === node.deviceId)} onOpenUpdateAll={onOpenUpdateAll} />
                : null,
            )}
          </td>
          <td className="pd-col-share" data-col="share" data-label={t('desktopDevices.share')}>{shareText}</td>
          <td className="pd-col-last" data-label={t('desktopDevices.lastActivityColumn')} title={node.lastActivityAt ?? ''}>
            {node.lastActivityAt ? age(node.lastActivityAt) : '—'}
          </td>
        </tr>
        {isDetailOpen ? (
          <tr className="pd-detail-row">
            <td colSpan={colCount}>
              <ThreadDetailCard
                node={node}
                buckets={buckets ?? bucketKeys.map(key => ({ key }))}
                granularity={granularity}
                timeZone={timeZone}
                metric={metric}
                usageColor={usageColor}
                onClose={() => setDetailKey(null)}
              />
            </td>
          </tr>
        ) : null}
        {isExpanded ? node.children.map(child => renderThreadNode(child, depth + 1)) : null}
      </Fragment>
    );
  };

  let offset = 0;
  const colNameLabel = t(dimensionLabelKey(dimension));
  const isThreadDim = dimension === 'thread';
  const rowCount = isThreadDim ? filteredThreads.length : flatRows.length;

  return (
    <div className="pd-breakdown" ref={tableRef}>
      <div className="pd-breakdown-bar">
        <span className="pd-bar-label">{t('desktopDevices.groupBy')}</span>
        <div className="pd-segment pd-group-segment" role="group" aria-label={t('desktopDevices.groupBy')}>
          {DIMENSIONS.map(dim => (
            <button key={dim} type="button" aria-pressed={dimension === dim} onClick={() => { onDimension(dim); donutState.setHighlighted(null); setDetailKey(null); }}>
              {t(dimensionLabelKey(dim))}
            </button>
          ))}
        </div>
        {unsupportedNotice.unsupportedDevices.length > 0 && !unsupportedNotice.allUnsupported ? (
          <Info
            message={t('desktopDevices.mixedFleetNotice', {
              updated: unsupportedNotice.supportedCount,
              devices: unsupportedNotice.unsupportedDevices.join(t('desktopDevices.listSeparator')),
            })}
          />
        ) : null}
        {showMapToggle ? (
          <div className="pd-segment pd-view-segment" role="group" aria-label={t('desktopDevices.viewMode')}>
            <button type="button" aria-pressed={viewMode === 'table'} onClick={() => onViewMode('table')}>{t('desktopDevices.viewTable')}</button>
            <button type="button" aria-pressed={viewMode === 'map'} onClick={() => onViewMode('map')}>{t('desktopDevices.viewMap')}</button>
          </div>
        ) : null}
        <label className="pd-search-box">
          <Search size={12} aria-hidden />
          <input
            type="search"
            value={search}
            onChange={event => setSearch(event.target.value)}
            placeholder={t('desktopDevices.searchBreakdown')}
            aria-label={t('desktopDevices.searchBreakdown')}
          />
          {search ? (
            <button type="button" className="pd-search-clear" aria-label={t('desktopDevices.closeDetails')} onClick={() => setSearch('')}>
              <X size={11} aria-hidden />
            </button>
          ) : null}
        </label>
      </div>

      {unsupportedNotice.allUnsupported && unsupportedNotice.unsupportedDevices.length > 0 ? (
        <div className="pd-fleet-notice" role="status">
          {`${t('desktopDevices.dimensionAllNeedUpdate')} (${unsupportedNotice.unsupportedDevices.join(t('desktopDevices.listSeparator'))})`}
        </div>
      ) : null}

      {unsupportedNotice.allUnsupported ? null : viewMode === 'map' && renderMap ? (
        renderMap({ rows: flatRows, threads: filteredThreads, totalMetric: dimTotalMetric })
      ) : (
        <>
          <div className={`pd-account-models${isThreadDim ? ' is-threads' : ''}${isModelDim ? ' is-models' : ''}`} data-refreshing={refreshing || undefined}>
            <div className="pd-donut-wrap">
              {/* UI principles §18 exception: retains the existing overview donut alongside the 5-part composition bars and full numeric table. */}
              <svg className="pd-donut" viewBox="0 0 180 180" role="group" aria-label={t('desktopDevices.models')} onMouseLeave={() => donutState.setHighlighted(null)}>
                <circle cx="90" cy="90" r="64" fill="none" stroke="var(--theme-hover)" strokeWidth="22" />
                {visibleDonutItems.filter(item => metricValue(item.row, metric) > 0).map(item => {
                  const share = visibleDonutMetric > 0 ? metricValue(item.row, metric) / visibleDonutMetric : 0;
                  const start = offset;
                  offset += share;
                  const label = `${item.label} · ${metric === 'tokens' ? exact(item.row.tokens) : exactCost(item.row)} · ${(share * 100).toFixed(1)}%`;
                  const highlighted = donutState.isHighlighted(item.id);
                  const dimmed = donutState.isDimmed(item.id);
                  return (
                    <circle
                      key={item.id}
                      data-donut-slice={item.id}
                      data-highlighted={highlighted || undefined}
                      data-dimmed={dimmed || undefined}
                      cx="90"
                      cy="90"
                      r="64"
                      fill="none"
                      stroke={item.color}
                      strokeOpacity={dimmed ? 0.22 : 1}
                      strokeWidth={highlighted ? 27 : 22}
                      pathLength="1"
                      strokeDasharray={`${share} ${1 - share}`}
                      strokeDashoffset={-start}
                      transform="rotate(-90 90 90)"
                      tabIndex={0}
                      aria-label={label}
                      onFocus={() => donutState.setHighlighted(item.id)}
                      onBlur={() => donutState.setHighlighted(null)}
                      onMouseEnter={() => donutState.setHighlighted(item.id)}
                    >
                      <title>{label}</title>
                    </circle>
                  );
                })}
                <text x="90" y="86" textAnchor="middle" className="pd-donut-value" style={{ fontSize: metric === 'cost' ? 17 : 21 }}>{totalValueText}</text>
                <text x="90" y="105" textAnchor="middle" className="pd-donut-caption">{t(metric === 'tokens' ? 'desktopDevices.tokens' : 'desktopDevices.cost')}</text>
              </svg>
              {focusedItem ? (
                <div role="tooltip" className="pd-donut-tip">
                  {focusedItem.label} · {metric === 'tokens' ? exact(focusedItem.row.tokens) : exactCost(focusedItem.row)}
                </div>
              ) : null}
              {emptyDonutNote ? <span className="pd-donut-empty">{emptyDonutNote}</span> : null}
              {donutLegendItems.length > 1 ? (
                <ChartLegend
                  items={donutLegendItems}
                  state={donutState}
                  compact
                  className="pd-donut-legend"
                  ariaLabel={`${t('desktopDevices.models')} · ${t('desktopDevices.chartLegend')}`}
                  testId="donut-legend"
                />
              ) : null}
            </div>

            <div className="pd-table-wrap">
              <table className={`pd-usage-table pd-breakdown-table${isThreadDim ? ' is-threads' : ''}${isModelDim ? ' is-models' : ''}`}>
                <thead>
                  <tr>
                    {sortHeader('name', colNameLabel, 'pd-col-name')}
                    {sortHeader('turns', t('desktopDevices.turnsColumn'), 'pd-col-turns')}
                    {sortHeader('tokens', t('desktopDevices.tokens'), 'pd-col-tokens')}
                    <th scope="col" className="pd-col-comp">{t('desktopDevices.compositionColumn')}</th>
                    {sortHeader('cost', t('desktopDevices.cost'), 'pd-col-cost')}
                    {isModelDim ? sortHeader('speed', t('desktopDevices.outputSpeed'), 'pd-col-speed') : null}
                    {sortHeader('share', t('desktopDevices.share'), 'pd-col-share')}
                    {sortHeader('last', t('desktopDevices.lastActivityColumn'), 'pd-col-last')}
                  </tr>
                </thead>
                <tbody>
                  {isThreadDim
                    ? filteredThreads.map(node => renderThreadNode(node, 0))
                    : flatRows.map(row => {
                        const isOpen = detailKey === row.id;
                        const shareText = dimTotalMetric && (metric !== 'cost' || row.costUsd != null)
                          ? `${(metricValue(row, metric) / dimTotalMetric * 100).toFixed(1)}%`
                          : '—';
                        const agentKey = dimension === 'agent' ? themeAgentKey(row.id) : undefined;
                        const eff = isModelDim ? efficiencyByModel?.get(row.id) : undefined;
                        const devList = isModelDim ? modelDevicesByModel?.get(row.id) : undefined;
                        const totalDevices = eff?.totalDevices ?? (devList?.length ?? 0);
                        const measuredDevices = eff?.measuredDevices ?? 0;
                        const totalModelTurns = Math.max(row.turns, eff?.totalModelTurns ?? 0);
                        const measuredTurns = eff?.speedTurns ?? 0;
                        const hasSpeed = eff?.combinedSpeedTokPerSec != null;
                        const isPartialDevices = hasSpeed && totalDevices > 1 && measuredDevices < totalDevices;
                        const hasOlderWithoutEff = (eff?.devicesWithoutEfficiency ?? 0) > 0 || (devList?.some(d => !d.hasEfficiency) ?? false);
                        const speedText = hasSpeed
                          ? t('desktopDevices.tokPerSec', { value: Math.round(eff!.combinedSpeedTokPerSec!) })
                          : '—';
                        const speedTitle = hasSpeed
                          ? isPartialDevices
                            ? t('desktopDevices.speedPartialDeviceCoverage', {
                                measuredDevices: exact(measuredDevices),
                                totalDevices: exact(totalDevices),
                                measuredTurns: exact(measuredTurns),
                                totalTurns: exact(totalModelTurns),
                                tokens: compact(eff!.speedOutputTokens),
                              })
                            : totalDevices > 1
                              ? t('desktopDevices.speedDeviceCoverage', {
                                  measuredDevices: exact(measuredDevices),
                                  totalDevices: exact(totalDevices),
                                  measuredTurns: exact(measuredTurns),
                                  totalTurns: exact(totalModelTurns),
                                  tokens: compact(eff!.speedOutputTokens),
                                })
                              : measuredTurns < totalModelTurns
                                ? t('desktopDevices.speedTurnCoverage', {
                                    measuredTurns: exact(measuredTurns),
                                    totalTurns: exact(totalModelTurns),
                                    tokens: compact(eff!.speedOutputTokens),
                                  })
                                : t('desktopDevices.speedSampleDetail', { turns: exact(measuredTurns), tokens: compact(eff!.speedOutputTokens) })
                          : hasOlderWithoutEff
                            ? t('desktopDevices.speedNoDeviceSamplesOlder', { turns: exact(totalModelTurns), devices: exact(Math.max(1, totalDevices)) })
                            : t('desktopDevices.insufficientSpeedSamples');
                        const showSpeedInfo = isPartialDevices || (!hasSpeed && hasOlderWithoutEff);
                        const rowUnpricedDevices = isModelDim
                          ? devList
                          : dimension === 'device'
                            ? accountUnpricedDevices?.filter(d => d.deviceId === row.id)
                            : undefined;
                        const isHighlighted = donutState.isHighlighted(row.id);
                        const isDimmed = donutState.isDimmed(row.id);
                        const isHiddenInDonut = donutState.isHidden(row.id);
                        const toggleOpen = () => setDetailKey(prev => (prev === row.id ? null : row.id));
                        return (
                          <Fragment key={row.id}>
                            <tr
                              data-active={isHighlighted || isOpen || undefined}
                              data-dimmed={isDimmed || undefined}
                              data-hidden-in-chart={isHiddenInDonut || undefined}
                              className={isOpen ? 'is-selected' : undefined}
                              tabIndex={0}
                              aria-expanded={isOpen}
                              onMouseEnter={() => { if (!isHiddenInDonut) donutState.setHighlighted(row.id); }}
                              onMouseLeave={() => donutState.setHighlighted(null)}
                              onFocus={() => { if (!isHiddenInDonut) donutState.setHighlighted(row.id); }}
                              onBlur={() => donutState.setHighlighted(null)}
                              onClick={event => {
                                if ((event.target as HTMLElement).closest('button, a')) return;
                                toggleOpen();
                              }}
                              onKeyDown={event => {
                                if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
                                  event.preventDefault();
                                  toggleOpen();
                                }
                              }}
                            >
                              <th scope="row" aria-label={row.label}>
                                <span className="pd-model-name" data-muted={row.id === '<synthetic>' || undefined}>
                                  <span className="pd-row-chevron" aria-hidden="true">
                                    {isOpen ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
                                  </span>
                                  {agentKey ? <AgentChip agent={agentKey} /> : <i style={{ background: swatchColor(dimension, row.id) }} />}
                                  <MiddleName name={row.label || t('desktopDevices.unknownModel')} />
                                  {dimension === 'workspace' && multiDevice && row.deviceName ? (
                                    <span className="pd-row-device-tag">{row.deviceName}</span>
                                  ) : null}
                                  {dimension === 'model' ? <Info label={t('desktopDevices.fullModelName')} message={row.label} /> : null}
                                </span>
                              </th>
                              <td className="pd-col-turns" data-label={t('desktopDevices.turnsColumn')} title={originHint}>{compact(row.turns)}</td>
                              <td className="pd-col-tokens" data-label={t('desktopDevices.tokens')}>
                                {usageNumber(<span title={exact(row.tokens)}>{row.tokenUnknown && !row.tokens ? '—' : compact(row.tokens)}</span>, <Info message={breakdownInfo(row)} />)}
                              </td>
                              <td className="pd-col-comp" data-label={t('desktopDevices.compositionColumn')}>
                                <CompositionBar row={row} />
                              </td>
                              <td className="pd-col-cost" data-label={t('desktopDevices.cost')} title={exactCost(row)}>
                                {usageNumber(
                                  costLabel(row),
                                  row.costUsd == null || row.unpricedTokens || row.partial
                                    ? <PriceCoverageInfo row={row} devices={rowUnpricedDevices} onOpenUpdateAll={onOpenUpdateAll} />
                                    : null,
                                )}
                              </td>
                              {isModelDim ? (
                                <td className="pd-col-speed" data-col="speed" data-label={t('desktopDevices.outputSpeed')} title={speedTitle}>
                                  {usageNumber(speedText, showSpeedInfo ? <Info message={speedTitle} /> : null)}
                                </td>
                              ) : null}
                              <td className="pd-col-share" data-col="share" data-label={t('desktopDevices.share')}>{shareText}</td>
                              <td className="pd-col-last" data-label={t('desktopDevices.lastActivityColumn')} title={row.lastActivityAt ?? ''}>
                                {row.lastActivityAt ? age(row.lastActivityAt) : '—'}
                              </td>
                            </tr>
                            {isOpen ? (
                              <tr className="pd-detail-row">
                                <td colSpan={colCount}>
                                  {isModelDim ? (
                                    <ModelRowDetail
                                      row={row}
                                      eff={eff}
                                      deviceBreakdown={devList}
                                      deviceColor={deviceColor}
                                      shareText={shareText}
                                      onOpenUpdateAll={onOpenUpdateAll}
                                    />
                                  ) : (
                                    <RowDetailInline row={row} shareText={shareText} />
                                  )}
                                </td>
                              </tr>
                            ) : null}
                          </Fragment>
                        );
                      })}
                  {rowCount === 0 ? (
                    <tr>
                      <td colSpan={colCount} className="pd-table-empty">
                        {query
                          ? t('desktopDevices.noMatchingRows')
                          : t(total.unknown ? 'desktopDevices.usageNeedsUpdate' : total.turns ? 'desktopDevices.noModels' : 'desktopDevices.noUsage')}
                        {!query && partial && !total.unknown ? <Info message={t('desktopDevices.usagePartial')} /> : null}
                        {!query && total.unknown && range !== 'all' && onShowAll ? (
                          <button type="button" className="pd-link" onClick={onShowAll}>{t('desktopDevices.usageShowAll')}</button>
                        ) : null}
                      </td>
                    </tr>
                  ) : null}
                </tbody>
                <tfoot>
                  <tr>
                    <th scope="row">{t('desktopDevices.total')}</th>
                    <td className="pd-col-turns" data-label={t('desktopDevices.turnsColumn')} title={originHint}>{total.unknown ? '—' : compact(total.turns)}</td>
                    <td className="pd-col-tokens" data-label={t('desktopDevices.tokens')} title={exact(total.tokens)}>
                      {usageNumber(total.unknown || (total.tokenUnknown && !total.tokens) ? '—' : compact(total.tokens))}
                    </td>
                    <td className="pd-col-comp">{!total.unknown ? <CompositionBar row={total} /> : null}</td>
                    <td className="pd-col-cost" data-label={t('desktopDevices.cost')} title={exactCost(total)}>
                      {usageNumber(
                        costLabel(total),
                        total.unpricedTokens || total.partial || total.costUsd == null
                          ? <PriceCoverageInfo row={total} devices={accountUnpricedDevices} onOpenUpdateAll={onOpenUpdateAll} />
                          : null,
                      )}
                    </td>
                    {isModelDim ? (
                      <td className="pd-col-speed" data-col="speed" data-label={t('desktopDevices.outputSpeed')}>
                        {totalSpeedTokPerSec != null ? t('desktopDevices.tokPerSec', { value: Math.round(totalSpeedTokPerSec) }) : '—'}
                      </td>
                    ) : null}
                    <td className="pd-col-share" data-label={t('desktopDevices.share')} />
                    <td className="pd-col-last" />
                  </tr>
                </tfoot>
              </table>
              <CompositionLegend />
            </div>
          </div>
        </>
      )}
    </div>
  );
}
