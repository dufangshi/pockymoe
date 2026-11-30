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

/** Minimum prior-window bases and max displayable percentage to avoid noisy deltas from near-zero baselines. */
const MIN_PRIOR_TOKENS = 10_000;
const MIN_PRIOR_COST_USD = 0.5;
const MIN_PRIOR_TURNS = 5;
const MIN_PRIOR_DURATION_SAMPLES = 3;
const MIN_PRIOR_DURATION_MS = 1_000;
const MIN_PRIOR_SPEED_TURNS = 2;
const MIN_CACHE_INPUT_TOKENS = 5_000;
const MAX_DISPLAY_DELTA_PCT = 500;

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
  isNew = false,
}: {
  delta: { arrow: '↑' | '↓' | '→'; text: string } | null;
  period: string | null;
  isNew?: boolean;
}) {
  const { t } = useI18n();
  if (!period) return null;
  if (isNew) {
    return (
      <span className="pd-kpi-new" title={t('desktopDevices.kpiNewHint', { period })}>
        {t('desktopDevices.kpiNew')}
      </span>
    );
  }
  if (!delta) return null;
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

  const tokenIsNew = Boolean(period && kpis.previous.tokens === 0 && kpis.tokens > 0);
  const tokenDelta = period
    ? formatDeltaPct(kpis.tokens, kpis.previous.tokens, { minBase: MIN_PRIOR_TOKENS, maxPct: MAX_DISPLAY_DELTA_PCT })
    : null;

  const costIsNew = Boolean(period && (kpis.previous.costUsd == null || kpis.previous.costUsd === 0) && kpis.previous.turns === 0 && kpis.costUsd != null && kpis.costUsd > 0);
  const costDelta = period
    ? formatDeltaPct(kpis.costUsd, kpis.previous.costUsd, { minBase: MIN_PRIOR_COST_USD, maxPct: MAX_DISPLAY_DELTA_PCT })
    : null;

  const turnsIsNew = Boolean(period && kpis.previous.turns === 0 && kpis.turns > 0);
  const turnsDelta = period
    ? formatDeltaPct(kpis.turns, kpis.previous.turns, { minBase: MIN_PRIOR_TURNS, maxPct: MAX_DISPLAY_DELTA_PCT })
    : null;

  const curHit = cacheHitRate(kpis.cachedTokens, kpis.inputTokens);
  const prevHit = kpis.previous.hasData ? cacheHitRate(kpis.previous.cachedTokens, kpis.previous.inputTokens) : null;
  const hitDelta = period && kpis.inputTokens >= MIN_CACHE_INPUT_TOKENS && kpis.previous.inputTokens >= MIN_CACHE_INPUT_TOKENS
    ? formatDeltaPoints(curHit, prevHit)
    : null;

  const durDelta = period && kpis.previous.durationSamples >= MIN_PRIOR_DURATION_SAMPLES
    ? formatDeltaPct(kpis.avgDurationMs, kpis.previous.avgDurationMs, { minBase: MIN_PRIOR_DURATION_MS, maxPct: MAX_DISPLAY_DELTA_PCT })
    : null;
  const speedDelta = period && kpis.previous.speedTurns >= MIN_PRIOR_SPEED_TURNS
    ? formatDeltaPct(kpis.combinedSpeedTokPerSec, kpis.previous.combinedSpeedTokPerSec, { minBase: 1, maxPct: MAX_DISPLAY_DELTA_PCT })
    : null;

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
          {period && (tokenDelta || tokenIsNew) ? (
            <DeltaText delta={tokenDelta} period={period} isNew={tokenIsNew} />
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
          {period && (costDelta || costIsNew) ? (
            <DeltaText delta={costDelta} period={period} isNew={costIsNew} />
          ) : (
            <span>{t('desktopDevices.noCostGuess')}</span>
          )}
        </span>
      </article>

      <article className="pd-kpi-card">
        <span className="pd-kpi-label">{t('desktopDevices.turnsColumn')}</span>
        <strong className="pd-kpi-value">{exact(kpis.turns)}</strong>
        <span className="pd-kpi-sub">
          {kpis.successRate != null ? <span>{t('desktopDevices.succeededRate', { pct: formatPercent(kpis.successRate) })}</span> : null}
          {period && (turnsDelta || turnsIsNew) ? <DeltaText delta={turnsDelta} period={period} isNew={turnsIsNew} /> : null}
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
