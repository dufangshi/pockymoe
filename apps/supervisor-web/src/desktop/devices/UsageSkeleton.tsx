import { useI18n } from '@pockymoe/thread-ui/i18n';

const ROW_WIDTHS = ['38%', '32%', '28%', '35%', '24%'] as const;
const BAR_HEIGHTS = [20, 35, 18, 60, 90, 70, 40, 25, 50, 30, 15, 22] as const;

export interface UsageLoadingInfo {
  /** Number of connected scoped devices being read in the current round. */
  total: number;
  /** Number of connected scoped devices that have settled (answered, unsupported, or failed). */
  done: number;
  /** Connected scoped devices whose fresh response for the active range/origin is still pending. */
  pendingIds: ReadonlySet<string>;
  /** Names of devices still pending. */
  pendingNames: string[];
  /** Device IDs displaying cached data while a fresh answer is in flight. */
  refreshingIds: ReadonlySet<string>;
}

export function UsageProgressBar({ total, done }: { total: number; done: number }) {
  const { t } = useI18n();
  if (total <= 0 || done >= total) return null;
  const pct = done === 0 ? 4 : Math.min(100, Math.round((done / total) * 100));
  return (
    <div
      className="pd-loading-progress"
      role="progressbar"
      aria-label={t('desktopDevices.loadingProgress')}
      aria-valuemin={0}
      aria-valuemax={total}
      aria-valuenow={done}
    >
      <span className="pd-loading-progress-fill" style={{ width: `${pct}%` }} />
    </div>
  );
}

/**
 * First-read skeleton for the usage breakdown (donut ring + table rows) using
 * the shared `.product-skeleton` animation (respecting `prefers-reduced-motion`).
 */
export function UsageBreakdownSkeleton({ pendingNames = [] }: { pendingNames?: string[] }) {
  const { t } = useI18n();
  return (
    <div className="pd-usage-skeleton" role="status" aria-busy="true" data-testid="usage-skeleton">
      <span className="sr-only">{t('desktopDevices.loadingProgress')}</span>
      <div className="pd-account-models" aria-hidden="true">
        <div className="pd-donut-wrap">
          <span className="product-skeleton pd-skeleton-donut" />
        </div>
        <div className="pd-skeleton-table">
          {ROW_WIDTHS.map((width, index) => (
            <div key={index} className="pd-skeleton-row">
              <span className="product-skeleton pd-skeleton-cell" style={{ width }} />
              <span className="pd-skeleton-spacer" />
              <span className="product-skeleton pd-skeleton-num" />
              <span className="product-skeleton pd-skeleton-num" />
              <span className="product-skeleton pd-skeleton-num" />
            </div>
          ))}
        </div>
      </div>
      {pendingNames.length > 0 ? (
        <p className="pd-loading-devices-note">
          {t('desktopDevices.readingPendingDevices', { devices: pendingNames.join(' · ') })}
        </p>
      ) : null}
    </div>
  );
}

/** First-read skeleton for the key figures row (6 KPI cards). */
export function UsageKpisSkeleton() {
  return (
    <div className="pd-kpis-skeleton" aria-hidden="true">
      {Array.from({ length: 6 }, (_, index) => (
        <div key={index} className="pd-kpi-skeleton-card">
          <span className="product-skeleton pd-skeleton-kpi-label" />
          <span className="product-skeleton pd-skeleton-kpi-value" />
          <span className="product-skeleton pd-skeleton-kpi-sub" />
        </div>
      ))}
    </div>
  );
}

/** First-read skeleton for the two trend charts. */
export function UsageChartsSkeleton() {
  const { t } = useI18n();
  return (
    <div className="pd-charts-grid pd-charts-skeleton" role="status" aria-busy="true" data-testid="usage-charts-skeleton">
      <span className="sr-only">{t('desktopDevices.loadingProgress')}</span>
      {[0, 1].map(panel => (
        <div key={panel} className="pd-chart-panel pd-chart-skeleton-panel" aria-hidden="true">
          <span className="product-skeleton pd-skeleton-chart-title" />
          <div className="pd-skeleton-bars">
            {BAR_HEIGHTS.map((height, index) => (
              <span
                key={index}
                className="product-skeleton pd-skeleton-bar"
                style={{ height: `${panel === 0 ? height : BAR_HEIGHTS[(index + 4) % BAR_HEIGHTS.length]!}%` }}
              />
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}
