import { useCallback, useEffect, useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { Select, useModalFocus } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import type { CustomUnit, CustomWindow, StatsWindowSpec } from './model';
import {
  customWindowLabel,
  isValidCustomWindow,
  PRESET_RANGES,
  rangeDisplayLabel,
} from './windowing';

export interface WindowRangeControlProps {
  value: StatsWindowSpec;
  onChange(next: StatsWindowSpec): void;
}

export function WindowRangeControl({ value, onChange }: WindowRangeControlProps) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const [rawNumber, setRawNumber] = useState(() => String(value.custom?.value ?? 6));
  const [unit, setUnit] = useState<CustomUnit>(() => value.custom?.unit ?? 'h');
  const [place, setPlace] = useState<{ top: number; left: number } | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const panelRef = useRef<HTMLDivElement | null>(null);

  const close = useCallback(() => {
    if (document.querySelector('[role="listbox"]')) return;
    setOpen(false);
  }, []);

  useModalFocus(panelRef, open, close, 'input');

  useEffect(() => {
    if (!open) return;
    setRawNumber(String(value.custom?.value ?? 6));
    setUnit(value.custom?.unit ?? 'h');
  }, [open, value.custom]);

  const reposition = useCallback(() => {
    const trigger = triggerRef.current;
    const panel = panelRef.current;
    if (!trigger || !panel) return;
    const rect = trigger.getBoundingClientRect();
    const vv = window.visualViewport;
    const vw = vv?.width ?? window.innerWidth;
    const vh = vv?.height ?? window.innerHeight;
    const offsetLeft = vv?.offsetLeft ?? 0;
    const offsetTop = vv?.offsetTop ?? 0;
    const panelW = panel.offsetWidth || 276;
    const panelH = panel.offsetHeight || 164;
    const margin = 8;
    const left = Math.max(offsetLeft + margin, Math.min(rect.right - panelW, offsetLeft + vw - panelW - margin));
    const belowTop = rect.bottom + 6;
    const fitsBelow = belowTop + panelH <= offsetTop + vh - margin;
    const top = fitsBelow ? belowTop : Math.max(offsetTop + margin, rect.top - panelH - 6);
    setPlace({ top, left });
  }, []);

  useLayoutEffect(() => {
    if (!open) { setPlace(null); return; }
    reposition();
  }, [open, reposition]);

  useEffect(() => {
    if (!open) return;
    const onOutside = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (panelRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      if (target instanceof Element && target.closest('[role="listbox"]')) return;
      setOpen(false);
    };
    const onReflow = () => reposition();
    document.addEventListener('pointerdown', onOutside);
    window.addEventListener('resize', onReflow);
    window.addEventListener('scroll', onReflow, true);
    window.visualViewport?.addEventListener('resize', onReflow);
    return () => {
      document.removeEventListener('pointerdown', onOutside);
      window.removeEventListener('resize', onReflow);
      window.removeEventListener('scroll', onReflow, true);
      window.visualViewport?.removeEventListener('resize', onReflow);
    };
  }, [open, reposition]);

  const parsedNum = /^\d+$/.test(rawNumber.trim()) ? Number(rawNumber.trim()) : NaN;
  const candidate: CustomWindow = { value: parsedNum, unit };
  const valid = isValidCustomWindow(candidate);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!valid) return;
    onChange({ range: 'custom', custom: candidate });
    setOpen(false);
  };

  const unitOptions = [
    { value: 'm', label: t('desktopDevices.unitMinutes') },
    { value: 'h', label: t('desktopDevices.unitHours') },
    { value: 'd', label: t('desktopDevices.unitDays') },
  ];

  const isCustomActive = value.range === 'custom' && Boolean(value.custom);

  return (
    <div className="pd-segment pd-range-segment" role="group" aria-label={t('desktopDevices.timeRange')}>
      {PRESET_RANGES.map(preset => (
        <button
          key={preset}
          type="button"
          aria-pressed={value.range === preset}
          title={rangeDisplayLabel(preset, t, true)}
          onClick={() => { setOpen(false); onChange({ range: preset }); }}
        >
          {rangeDisplayLabel(preset, t, false)}
        </button>
      ))}
      <button
        ref={triggerRef}
        type="button"
        aria-pressed={isCustomActive}
        aria-haspopup="dialog"
        aria-expanded={open}
        title={t('desktopDevices.customRangeTitle')}
        onClick={() => setOpen(v => !v)}
      >
        {isCustomActive && value.custom ? customWindowLabel(value.custom, t) : t('desktopDevices.customRange')}
      </button>

      {open
        ? createPortal(
            <div
              ref={panelRef}
              role="dialog"
              aria-label={t('desktopDevices.customRangeTitle')}
              className="pd-custom-window-popover"
              data-testid="custom-window-popover"
              style={place ? { top: place.top, left: place.left } : { top: -9999, left: -9999 }}
            >
              <form onSubmit={submit} className="pd-custom-window-form">
                <strong className="pd-custom-window-title">{t('desktopDevices.customRangeTitle')}</strong>
                <p className="pd-custom-window-hint">{t('desktopDevices.customRangeHint')}</p>
                <div className="pd-custom-window-fields">
                  <input
                    type="number"
                    inputMode="numeric"
                    min={1}
                    max={525600}
                    step={1}
                    aria-label={t('desktopDevices.customDuration')}
                    className="pd-custom-window-input"
                    value={rawNumber}
                    onChange={event => setRawNumber(event.target.value)}
                  />
                  <Select
                    className="pd-select pd-custom-window-unit"
                    aria-label={t('desktopDevices.customUnit')}
                    value={unit}
                    options={unitOptions}
                    onValueChange={next => setUnit(next as CustomUnit)}
                  />
                </div>
                {!valid ? <p className="pd-custom-window-error" role="alert">{t('desktopDevices.customRangeInvalid')}</p> : null}
                <div className="form-dialog-actions pd-custom-window-actions">
                  <button type="button" className="relay-button-secondary" onClick={() => setOpen(false)}>
                    {t('desktopDevices.cancel')}
                  </button>
                  <button type="submit" className="relay-button-primary" disabled={!valid}>
                    {t('desktopDevices.apply')}
                  </button>
                </div>
              </form>
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}
