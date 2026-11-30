import { useI18n } from '@pockymoe/thread-ui/i18n';
import {
  cacheHitRate,
  compact,
  duration,
  exact,
  formatDeltaPct,
  formatDeltaPoints,
  formatPercent,
  money,
  type StatsRange,
} from './model';
import { costLabel, type MergedKpis } from './usage';
import { Info } from './UsagePanel';

function priorPeriodLabel(range: StatsRange, t: ReturnType<typeof useI18n>['t']): string | null {
  if (range === '1h') return t('desktopDevices.vsPrior1h');
  if (range === '24h') return t('desktopDevices.vsPrior24h');
  if (range === 'today') return t('desktopDevices.vsYesterday');
  if (range === '7d') return t('desktopDevices.vsPrior7d');
  if (range === '30d') return t('desktopDevices.vsPrior30d');
  if (range === 'custom') return t('desktopDevices.vsPriorPeriod');
  return null;
}

function DeltaText({
  delta,
  period,
}: {
  delta: { arrow: '↑' | '↓' | '→'; text: string } | null;
  period: string | null;
}) {
  const { t } = useI18n();
  if (!delta || !period) return null;
  return (
    <span className="pd-kpi-delta">
      {t('desktopDevices.deltaVsPeriod', { arrow: delta.arrow, value: delta.text, period })}
    </span>
  );
}

export function UsageKpis({
  kpis,
  range,
  refreshing = false,
}: {
  kpis: MergedKpis;
  range: StatsRange;
  refreshing?: boolean;
}) {
  const { t, formatNumber } = useI18n();
  const period = kpis.previous.hasData ? priorPeriodLabel(range, t) : null;

  const tokenDelta = period ? formatDeltaPct(kpis.tokens, kpis.previous.tokens) : null;
  const costDelta = period ? formatDeltaPct(kpis.costUsd, kpis.previous.costUsd) : null;
  const turnsDelta = period ? formatDeltaPct(kpis.turns, kpis.previous.turns) : null;

  const curHit = cacheHitRate(kpis.cachedTokens, kpis.inputTokens);
  const prevHit = kpis.previous.hasData ? cacheHitRate(kpis.previous.cachedTokens, kpis.previous.inputTokens) : null;
  const hitDelta = period ? formatDeltaPoints(curHit, prevHit) : null;

  const durDelta = period ? formatDeltaPct(kpis.avgDurationMs, kpis.previous.avgDurationMs) : null;
  const speedDelta = period ? formatDeltaPct(kpis.combinedSpeedTokPerSec, kpis.previous.combinedSpeedTokPerSec) : null;

  const costRowLike = {
    turns: kpis.turns,
    tokens: kpis.tokens,
    inputTokens: kpis.inputTokens,
    outputTokens: kpis.outputTokens,
    cachedTokens: kpis.cachedTokens,
    cacheWriteTokens: kpis.cacheWriteTokens,
    reasoningTokens: kpis.reasoningTokens,
    costUsd: kpis.costUsd,
    unpricedTokens: kpis.unpricedTokens,
    partial: kpis.partial,
  };
  const costText = costLabel(costRowLike);
  const exactCostText = kpis.costUsd == null
    ? '—'
    : `${kpis.unpricedTokens || kpis.partial ? '≥ ' : ''}$${formatNumber(kpis.costUsd, { maximumSignificantDigits: 12 })}`;
  const priceHint = kpis.costUsd == null
    ? t('desktopDevices.priceUnknown')
    : kpis.unpricedTokens
      ? t('desktopDevices.priceCoverage', { tokens: exact(kpis.unpricedTokens) })
      : t('desktopDevices.unpricedUnknown');

  const speedText = kpis.combinedSpeedTokPerSec != null
    ? t('desktopDevices.tokPerSec', { value: Math.round(kpis.combinedSpeedTokPerSec) })
    : '—';
  const speedInfo = kpis.speedTurns > 0
    ? t('desktopDevices.speedSampleDetail', { turns: exact(kpis.speedTurns), tokens: compact(kpis.speedOutputTokens) })
    : t('desktopDevices.insufficientSpeedSamples');

  return (
    <div className="pd-kpis" data-testid="usage-kpis" data-refreshing={refreshing || undefined}>
      <article className="pd-kpi-card">
        <span className="pd-kpi-label">{t('desktopDevices.tokens')}</span>
        <strong className="pd-kpi-value" title={exact(kpis.tokens)}>{compact(kpis.tokens)}</strong>
        <span className="pd-kpi-sub">
          {tokenDelta && period ? (
            <DeltaText delta={tokenDelta} period={period} />
          ) : kpis.cachedTokens > 0 ? (
            <span>{t('desktopDevices.cachedInputHint', { value: compact(kpis.cachedTokens) })}</span>
          ) : (
            <span>&nbsp;</span>
          )}
        </span>
      </article>

      <article className="pd-kpi-card">
        <span className="pd-kpi-label">
          {t('desktopDevices.equivalentCost')}
          {kpis.costUsd == null || kpis.unpricedTokens > 0 || kpis.partial ? <Info message={priceHint} /> : null}
        </span>
        <strong className="pd-kpi-value" title={exactCostText}>{costText}</strong>
        <span className="pd-kpi-sub">
          {costDelta && period ? <DeltaText delta={costDelta} period={period} /> : <span>{t('desktopDevices.noCostGuess')}</span>}
        </span>
      </article>

      <article className="pd-kpi-card">
        <span className="pd-kpi-label">{t('desktopDevices.turnsColumn')}</span>
        <strong className="pd-kpi-value">{exact(kpis.turns)}</strong>
        <span className="pd-kpi-sub">
          {kpis.successRate != null ? <span>{t('desktopDevices.succeededRate', { pct: formatPercent(kpis.successRate) })}</span> : null}
          {turnsDelta && period ? <DeltaText delta={turnsDelta} period={period} /> : null}
        </span>
      </article>

      <article className="pd-kpi-card">
        <span className="pd-kpi-label">
          {t('desktopDevices.cacheHitRate')}
          <Info message={t('desktopDevices.cacheHitFormula')} />
        </span>
        <strong className="pd-kpi-value">{formatPercent(curHit)}</strong>
        <span className="pd-kpi-sub">
          {kpis.cacheSavingsUsd != null && kpis.cacheSavingsUsd > 0 ? (
            <span>{t('desktopDevices.cacheSavedEstimate', { amount: money(kpis.cacheSavingsUsd) })}</span>
          ) : null}
          {hitDelta && period ? <DeltaText delta={hitDelta} period={period} /> : null}
        </span>
      </article>

      <article className="pd-kpi-card">
        <span className="pd-kpi-label">
          {t('desktopDevices.avgTurn')}
          <Info message={t('desktopDevices.durationDefinition')} />
        </span>
        <strong className="pd-kpi-value">{duration(kpis.avgDurationMs)}</strong>
        <span className="pd-kpi-sub">
          {kpis.p50DurationMs != null ? (
            <span>{t('desktopDevices.medianDuration', { duration: duration(kpis.p50DurationMs) })}</span>
          ) : null}
          {durDelta && period ? <DeltaText delta={durDelta} period={period} /> : null}
        </span>
      </article>

      <article className="pd-kpi-card">
        <span className="pd-kpi-label">
          {t('desktopDevices.outputSpeed')}
          <Info message={speedInfo} />
        </span>
        <strong className="pd-kpi-value">{speedText}</strong>
        <span className="pd-kpi-sub">
          <span>{t('desktopDevices.parentAgentOnly')}</span>
          {speedDelta && period ? <DeltaText delta={speedDelta} period={period} /> : null}
        </span>
      </article>
    </div>
  );
}
