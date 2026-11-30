import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { ChartLegend, useChartSeriesState, type ChartLegendItem } from './ChartLegend';

beforeEach(() => {
  window.sessionStorage.clear();
  setLocale('en', false);
});

afterEach(() => {
  window.sessionStorage.clear();
  setLocale('en', false);
});

function Harness({ chartId, items }: { chartId: string; items: readonly ChartLegendItem[] }) {
  const state = useChartSeriesState(chartId, items.map(i => i.id));
  return (
    <div>
      <div data-testid="chart-marks">
        {items.map(item => (
          <div
            key={item.id}
            data-mark={item.id}
            data-highlighted={state.isHighlighted(item.id) || undefined}
            data-dimmed={state.isDimmed(item.id) || undefined}
            data-hidden={state.isHidden(item.id) || undefined}
            tabIndex={0}
            {...state.seriesProps(item.id)}
          >
            {item.label}
          </div>
        ))}
      </div>
      <div data-testid="visible-list">{state.visibleIds.join(',')}</div>
      <ChartLegend items={items} state={state} testId="test-legend" />
    </div>
  );
}

const sampleItems: ChartLegendItem[] = [
  { id: 'claude', label: 'Claude', color: 'var(--usage-category-3)', shape: 'line' },
  { id: 'gemini', label: 'Gemini', color: 'var(--usage-category-6)', shape: 'line' },
  { id: '__other__', label: 'Other', color: 'var(--usage-other)', detail: 'Includes 2 items: haiku (500K), mini (100K)', showDetailInfo: true, shape: 'bar' },
];

it('highlights on hover and keyboard focus, dims siblings, and synchronizes with chart marks', () => {
  render(<Harness chartId="sync-test" items={sampleItems} />);
  const legend = screen.getByTestId('test-legend');
  const claudeBtn = legend.querySelector('[data-legend-id="claude"]') as HTMLButtonElement;
  const geminiBtn = legend.querySelector('[data-legend-id="gemini"]') as HTMLButtonElement;
  const claudeMark = document.querySelector('[data-mark="claude"]') as HTMLElement;
  const geminiMark = document.querySelector('[data-mark="gemini"]') as HTMLElement;

  // Hover legend item emphasizes Claude and dims Gemini in both legend and chart marks.
  fireEvent.mouseEnter(claudeBtn);
  expect(claudeBtn).toHaveAttribute('data-highlighted', 'true');
  expect(geminiBtn).toHaveAttribute('data-dimmed', 'true');
  expect(claudeMark).toHaveAttribute('data-highlighted', 'true');
  expect(geminiMark).toHaveAttribute('data-dimmed', 'true');
  fireEvent.mouseLeave(claudeBtn);
  expect(claudeBtn).not.toHaveAttribute('data-highlighted');
  expect(geminiMark).not.toHaveAttribute('data-dimmed');

  // Keyboard focus on a chart mark emphasizes that series in the legend too.
  fireEvent.focus(geminiMark);
  expect(geminiBtn).toHaveAttribute('data-highlighted', 'true');
  expect(claudeBtn).toHaveAttribute('data-dimmed', 'true');
  fireEvent.blur(geminiMark);
  expect(geminiBtn).not.toHaveAttribute('data-highlighted');
});

it('toggles visibility on click, remembers per chart in sessionStorage, and supports keyboard navigation and Show all', () => {
  const view = render(<Harness chartId="persist-test" items={sampleItems} />);
  const legend = screen.getByTestId('test-legend');
  const claudeBtn = legend.querySelector('[data-legend-id="claude"]') as HTMLButtonElement;
  const geminiBtn = legend.querySelector('[data-legend-id="gemini"]') as HTMLButtonElement;
  const otherBtn = legend.querySelector('[data-legend-id="__other__"]') as HTMLButtonElement;

  // Keyboard arrow / Home / End navigation moves focus between legend items.
  claudeBtn.focus();
  fireEvent.keyDown(claudeBtn, { key: 'ArrowRight' });
  expect(document.activeElement).toBe(geminiBtn);
  fireEvent.keyDown(geminiBtn, { key: 'End' });
  expect(document.activeElement).toBe(otherBtn);
  fireEvent.keyDown(otherBtn, { key: 'Home' });
  expect(document.activeElement).toBe(claudeBtn);

  // Clicking toggles Claude off and persists to sessionStorage.
  expect(claudeBtn).toHaveAttribute('aria-pressed', 'true');
  fireEvent.click(claudeBtn);
  expect(claudeBtn).toHaveAttribute('aria-pressed', 'false');
  expect(claudeBtn).toHaveAttribute('data-hidden', 'true');
  expect(screen.getByTestId('visible-list')).toHaveTextContent('gemini,__other__');
  expect(window.sessionStorage.getItem('pockymoe.stats.chartHidden.persist-test')).toBe('["claude"]');

  // Re-mounting restores the session-toggled state for the same chartId.
  view.unmount();
  render(<Harness chartId="persist-test" items={sampleItems} />);
  expect(screen.getByTestId('visible-list')).toHaveTextContent('gemini,__other__');
  expect(screen.getByTestId('test-legend').querySelector('[data-legend-id="claude"]')).toHaveAttribute('aria-pressed', 'false');

  // Show all resets every hidden series and clears sessionStorage.
  fireEvent.click(screen.getByRole('button', { name: 'Show all' }));
  expect(screen.getByTestId('visible-list')).toHaveTextContent('claude,gemini,__other__');
  expect(window.sessionStorage.getItem('pockymoe.stats.chartHidden.persist-test')).toBeNull();
});

it('shows contained items in tooltip and Info popover when hovering or focusing Other', () => {
  render(<Harness chartId="other-detail-test" items={sampleItems} />);
  const otherBtn = screen.getByTestId('test-legend').querySelector('[data-legend-id="__other__"]') as HTMLButtonElement;
  fireEvent.focus(otherBtn);
  expect(screen.getByRole('tooltip')).toHaveTextContent('Includes 2 items: haiku (500K), mini (100K)');
  fireEvent.blur(otherBtn);
  expect(screen.queryByRole('tooltip')).toBeNull();
  // Touch-accessible Info button opens the same detail in a dialog bubble.
  fireEvent.click(document.querySelector('button.pd-legend-info')!);
  expect(screen.getByRole('dialog')).toHaveTextContent('haiku (500K)');
});
