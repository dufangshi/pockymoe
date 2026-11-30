import { translate, useI18n } from '@pockymoe/thread-ui/i18n';

const CHIP_WIDTHS = ['w-20', 'w-28', 'w-24', 'w-24', 'w-28'] as const;

/**
 * Shared loading placeholder for settings panels on their first read.
 * Built from theme tokens (`--theme-muted`, `--theme-border`), reusing the
 * reviewed `product-skeleton` animation (respecting `prefers-reduced-motion`).
 */
export function SettingsSkeleton({
  variant = 'rows',
  rows = 3,
  label,
  className,
}: {
  variant?: 'rows' | 'chips';
  rows?: number;
  label?: string;
  className?: string;
}) {
  useI18n();
  const statusLabel = label ?? translate('files.loading');
  if (variant === 'chips') {
    return (
      <div
        className={`settings-skeleton-harnesses${className ? ` ${className}` : ''}`}
        role="status"
        aria-busy="true"
        data-testid="settings-skeleton"
      >
        <span className="sr-only">{statusLabel}</span>
        <div className="settings-harness-picker flex flex-wrap gap-2 pb-4" aria-hidden="true">
          {CHIP_WIDTHS.map((width, index) => (
            <span key={index} className={`product-skeleton settings-skeleton-chip ${width}`} />
          ))}
        </div>
        <div className="settings-skeleton-detail" aria-hidden="true">
          <div className="settings-skeleton-row">
            <div className="settings-skeleton-lines">
              <span className="product-skeleton settings-skeleton-title settings-skeleton-w-1" />
              <span className="product-skeleton settings-skeleton-sub settings-skeleton-sub-w-2" />
            </div>
            <span className="product-skeleton settings-skeleton-control" />
          </div>
          <div className="settings-skeleton-row">
            <div className="settings-skeleton-lines">
              <span className="product-skeleton settings-skeleton-title settings-skeleton-w-2" />
              <span className="product-skeleton settings-skeleton-sub settings-skeleton-sub-w-1" />
            </div>
            <span className="product-skeleton settings-skeleton-control" />
          </div>
        </div>
      </div>
    );
  }
  return (
    <div
      className={`settings-skeleton${className ? ` ${className}` : ''}`}
      role="status"
      aria-busy="true"
      data-testid="settings-skeleton"
    >
      <span className="sr-only">{statusLabel}</span>
      {Array.from({ length: rows }, (_, index) => (
        <div key={index} className="settings-skeleton-row" aria-hidden="true">
          <div className="settings-skeleton-lines">
            <span className={`product-skeleton settings-skeleton-title settings-skeleton-w-${(index % 3) + 1}`} />
            <span className={`product-skeleton settings-skeleton-sub settings-skeleton-sub-w-${(index % 3) + 1}`} />
          </div>
          <span className="product-skeleton settings-skeleton-control" />
        </div>
      ))}
    </div>
  );
}
