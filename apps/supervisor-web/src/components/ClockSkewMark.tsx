import { useRef, useState } from 'react';
import { ClockAlert } from 'lucide-react';
import { getLocale, useI18n } from '@pockymoe/thread-ui/i18n';
import { AnchoredPopover } from './AnchoredPopover';

// Web-owned copy for a device whose clock is off by more than a minute
// (`clockSkewMs`, docs/auth-and-connectivity-modes.md "Device clocks").
const messages = {
  label: ['时钟偏差 {amount}', 'Clock off by {amount}'],
  title: ['这台设备的时钟偏差 {amount}', 'This device’s clock is off by {amount}'],
  ahead: ['它比 Relay 快 {amount}。', 'It is {amount} ahead of the relay. '],
  behind: ['它比 Relay 慢 {amount}。', 'It is {amount} behind the relay. '],
  detail: [
    'Relay 会把它报告的时间换算到自己的时钟上，通知照常送达。在这台设备上打开自动设置日期和时间即可修正。',
    'The relay moves the times it reports onto its own clock, so its notifications still arrive. Turn on automatic date and time on the device to fix it.',
  ],
} as const;

function text(key: keyof typeof messages, amount: string) {
  return messages[key][getLocale() === 'zh-CN' ? 0 : 1].replace('{amount}', amount);
}

/** "5 minutes", "3 hours", "2 days": how far off a clock is, in the reader's language. */
export function clockSkewAmount(skewMs: number, locale: string = getLocale()): string {
  const seconds = Math.abs(skewMs) / 1000;
  const [value, unit] = seconds < 3600 ? [Math.max(1, Math.round(seconds / 60)), 'minute']
    : seconds < 2 * 86400 ? [Math.round(seconds / 3600), 'hour']
      : [Math.round(seconds / 86400), 'day'];
  return new Intl.NumberFormat(locale, { style: 'unit', unit, unitDisplay: 'long' }).format(value);
}

/**
 * A device whose clock is off, beside its other states on the device page
 * (protection, isolation): a clock with the words, tapped for what it means
 * (docs/ui-principles.md §6, "设备连接状态"). The relay reports it only past
 * a minute; nothing shows otherwise.
 */
export function ClockSkewMark({ skewMs }: { skewMs: number | null | undefined }) {
  useI18n();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  if (!skewMs) return null;
  const amount = clockSkewAmount(skewMs);
  const label = text('label', amount);
  return (
    <>
      <button
        aria-expanded={open}
        aria-haspopup="dialog"
        className="device-status-chip"
        data-testid="clock-skew-mark"
        data-tone="warn"
        onClick={() => setOpen(!open)}
        ref={trigger}
        type="button"
      >
        <ClockAlert aria-hidden="true" size={14} />
        <span>{label}</span>
      </button>
      <AnchoredPopover anchor={trigger} label={label} onClose={() => setOpen(false)} open={open}>
        <p className="font-semibold text-[var(--theme-fg)]">{text('title', amount)}</p>
        <p className="text-[var(--theme-fg-muted)]">{text(skewMs > 0 ? 'ahead' : 'behind', amount)}{text('detail', amount)}</p>
      </AnchoredPopover>
    </>
  );
}
