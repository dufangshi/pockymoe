import { useEffect, useMemo, useRef, useState, type CSSProperties } from 'react';
import { Link } from 'react-router-dom';
import { ArrowUpRight } from 'lucide-react';
import { MiddleName, squarify, type MapRect } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { threadHref } from '../../lib/relayRoutes';
import {
  cacheHitRate,
  compact,
  exact,
  formatPercent,
  OTHER_ENTITY_IDS,
  type ModelFamily,
  type ThreadModelUsage,
  type TurnOrigin,
  type UsageValues,
} from './model';
import {
  costLabel,
  metricValue,
  modelLabel,
  type BreakdownDimension,
  type ThreadTreeNode,
  type UsageMetric,
  type UsageRow,
} from './usage';
import { CompositionBar } from './UsageBreakdown';
import { useUsageColors } from './UsageColors';

interface MapItem {
  key: string;
  label: string;
  subtitle?: string | undefined;
  color: string;
  legendKey: string;
  legendLabel: string;
  row: UsageValues;
  weight: number;
  href?: string | undefined;
  models?: readonly ThreadModelUsage[] | undefined;
}

const DEFAULT_SIZE = { width: 720, height: 340 };
const GROUP_HEADER_H = 22;
const GROUP_PAD = 4;
const TILE_GAP = 3;

function primaryModelOf(models: readonly ThreadModelUsage[]): string {
  return models[0]?.model ?? 'unknown';
}

function collectMapChildren(node: ThreadTreeNode): ThreadTreeNode[] {
  const out: ThreadTreeNode[] = [];
  const walk = (n: ThreadTreeNode) => {
    for (const c of n.children) {
      out.push(c);
      if (c.children.length) walk(c);
    }
  };
  walk(node);
  return out;
}

export interface UsageMapProps {
  dimension: BreakdownDimension;
  metric: UsageMetric;
  rows: UsageRow[];
  threads: ThreadTreeNode[];
  totalMetric: number;
  multiDevice: boolean;
  refreshing?: boolean;
}

export function UsageMap({
  dimension,
  metric,
  rows,
  threads,
  totalMetric,
  multiDevice,
  refreshing = false,
}: UsageMapProps) {
  const { t } = useI18n();
  const { modelColor, familyColor, deviceColor, originColor, agentColor, workspaceColor } = useUsageColors();
  const stageRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState(DEFAULT_SIZE);
  const [hoveredKey, setHoveredKey] = useState<string | null>(null);
  const [pinnedKey, setPinnedKey] = useState<string | null>(null);

  useEffect(() => {
    const el = stageRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      if (rect.width >= 120) {
        const height = Math.max(260, Math.min(400, Math.round(rect.width * 0.48)));
        setSize(prev => (Math.abs(prev.width - rect.width) < 2 && prev.height === height ? prev : { width: Math.round(rect.width), height }));
      }
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const colorForModel = (modelId: string) => {
    const color = modelColor(modelId);
    const isOther = OTHER_ENTITY_IDS.has(modelId);
    return {
      color,
      legendKey: isOther ? '__other__' : modelId,
      legendLabel: isOther ? t('desktopDevices.otherCategory') : modelLabel(modelId),
    };
  };

  const colorForFlatRow = (row: UsageRow) => {
    let color: string;
    if (dimension === 'model') color = modelColor(row.id);
    else if (dimension === 'family') color = familyColor(row.id as ModelFamily);
    else if (dimension === 'device') color = deviceColor(row.id);
    else if (dimension === 'origin') color = originColor(row.id as TurnOrigin);
    else if (dimension === 'agent') color = agentColor(row.id);
    else color = workspaceColor(row.id);
    const isOther = OTHER_ENTITY_IDS.has(row.id);
    return {
      color,
      legendKey: isOther ? '__other__' : row.id,
      legendLabel: isOther ? t('desktopDevices.otherCategory') : row.label,
    };
  };

  const {
    outerThreads,
    flatLayout,
    rankedItems,
    itemsByKey,
    legend,
  } = useMemo(() => {
    const mapByKey = new Map<string, MapItem>();
    const legendMap = new Map<string, { key: string; label: string; color: string; weight: number }>();
    const addLegend = (key: string, label: string, color: string, weight: number) => {
      const cur = legendMap.get(key);
      if (cur) cur.weight += weight;
      else legendMap.set(key, { key, label, color, weight });
    };

    const bounds: MapRect = { x: 0, y: 0, width: size.width, height: size.height };

    if (dimension === 'thread') {
      const sortedRoots = [...threads]
        .filter(n => metricValue(n.total, metric) > 0)
        .sort((a, b) => metricValue(b.total, metric) - metricValue(a.total, metric));

      const laidOutRoots = squarify(sortedRoots, n => metricValue(n.total, metric), bounds);
      const ranked: MapItem[] = [];

      const computedRoots = laidOutRoots.map(({ item: root, rect }) => {
        const rootPrimary = primaryModelOf(root.models);
        const rootCol = colorForModel(rootPrimary);
        const rootHref = !root.deleted && !root.isOthers ? threadHref(root.threadId, root.deviceId) : undefined;
        const rootSubtitleParts: string[] = [];
        if (multiDevice && !root.deleted && !root.isOthers) rootSubtitleParts.push(root.deviceName);
        if (root.workspaceLabel) rootSubtitleParts.push(root.workspaceLabel);
        const rootItem: MapItem = {
          key: root.key,
          label: root.title,
          subtitle: rootSubtitleParts.join(' · ') || undefined,
          color: rootCol.color,
          legendKey: rootCol.legendKey,
          legendLabel: rootCol.legendLabel,
          row: root.total,
          weight: metricValue(root.total, metric),
          href: rootHref,
          models: root.models,
        };
        mapByKey.set(rootItem.key, rootItem);

        const descendants = collectMapChildren(root);
        const canNest = descendants.length > 0 && rect.width >= 112 && rect.height >= 72;

        if (descendants.length > 0) {
          const innerItems: MapItem[] = [];
          const selfWeight = metricValue(root.self, metric);
          if (selfWeight > 0) {
            const selfCol = colorForModel(primaryModelOf(root.selfModels.length ? root.selfModels : root.models));
            const selfItem: MapItem = {
              key: `${root.key}::self`,
              label: root.title,
              subtitle: t('desktopDevices.mainThread'),
              color: selfCol.color,
              legendKey: selfCol.legendKey,
              legendLabel: selfCol.legendLabel,
              row: root.self,
              weight: selfWeight,
              href: rootHref,
              models: root.selfModels.length ? root.selfModels : root.models,
            };
            innerItems.push(selfItem);
            mapByKey.set(selfItem.key, selfItem);
            addLegend(selfCol.legendKey, selfCol.legendLabel, selfCol.color, selfWeight);
            ranked.push(selfItem);
          }
          for (const child of descendants) {
            const cw = metricValue(child.self, metric);
            if (cw <= 0) continue;
            const childCol = colorForModel(primaryModelOf(child.selfModels.length ? child.selfModels : child.models));
            const childItem: MapItem = {
              key: child.key,
              label: child.title,
              subtitle: root.title,
              color: childCol.color,
              legendKey: childCol.legendKey,
              legendLabel: childCol.legendLabel,
              row: child.self,
              weight: cw,
              href: !child.deleted && !child.isOthers ? threadHref(child.threadId, child.deviceId) : undefined,
              models: child.selfModels.length ? child.selfModels : child.models,
            };
            innerItems.push(childItem);
            mapByKey.set(childItem.key, childItem);
            addLegend(childCol.legendKey, childCol.legendLabel, childCol.color, cw);
            ranked.push(childItem);
          }
          innerItems.sort((a, b) => b.weight - a.weight);
          const innerBounds: MapRect = {
            x: 0,
            y: 0,
            width: Math.max(0, rect.width - TILE_GAP - GROUP_PAD * 2),
            height: Math.max(0, rect.height - TILE_GAP - GROUP_HEADER_H - GROUP_PAD * 2),
          };
          const nested = canNest && innerItems.length > 0
            ? squarify(innerItems, item => item.weight, innerBounds)
            : [];
          if (!nested.length && !ranked.some(r => r.key === rootItem.key)) {
            addLegend(rootCol.legendKey, rootCol.legendLabel, rootCol.color, rootItem.weight);
          }
          return { root, rootItem, rect, nested };
        }

        addLegend(rootCol.legendKey, rootCol.legendLabel, rootCol.color, rootItem.weight);
        ranked.push(rootItem);
        return { root, rootItem, rect, nested: [] as { item: MapItem; rect: MapRect }[] };
      });

      ranked.sort((a, b) => b.weight - a.weight || a.label.localeCompare(b.label));
      const legendList = [...legendMap.values()].sort((a, b) => (a.key === '__other__' ? 1 : b.key === '__other__' ? -1 : b.weight - a.weight));
      return { outerThreads: computedRoots, flatLayout: [] as { item: MapItem; rect: MapRect }[], rankedItems: ranked, itemsByKey: mapByKey, legend: legendList };
    }

    const flatItems: MapItem[] = [...rows]
      .filter(row => !row.unknown && metricValue(row, metric) > 0)
      .sort((a, b) => metricValue(b, metric) - metricValue(a, metric))
      .map(row => {
        const col = colorForFlatRow(row);
        const w = metricValue(row, metric);
        addLegend(col.legendKey, col.legendLabel, col.color, w);
        const item: MapItem = {
          key: row.id,
          label: row.label,
          subtitle: multiDevice && dimension === 'workspace' ? row.deviceName : undefined,
          color: col.color,
          legendKey: col.legendKey,
          legendLabel: col.legendLabel,
          row,
          weight: w,
        };
        mapByKey.set(item.key, item);
        return item;
      });

    const laidOutFlat = squarify(flatItems, item => item.weight, bounds);
    const legendList = [...legendMap.values()].sort((a, b) => (a.key === '__other__' ? 1 : b.key === '__other__' ? -1 : b.weight - a.weight));
    return { outerThreads: [], flatLayout: laidOutFlat, rankedItems: flatItems, itemsByKey: mapByKey, legend: legendList };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [dimension, metric, rows, threads, size.width, size.height, multiDevice, modelColor, familyColor, deviceColor, originColor, agentColor, workspaceColor, t]);

  const activeKey = hoveredKey ?? pinnedKey;
  const activeItem = activeKey ? itemsByKey.get(activeKey) ?? null : null;
  const maxRanked = Math.max(1, rankedItems[0]?.weight ?? 1);
  const effectiveTotal = Math.max(1, totalMetric || rankedItems.reduce((sum, item) => sum + item.weight, 0));

  const formatMetric = (row: UsageValues) => (metric === 'tokens' ? compact(row.tokens) : costLabel(row));
  const colorByLabel = dimension === 'thread'
    ? t('desktopDevices.model')
    : dimension === 'family'
      ? t('desktopDevices.groupFamily')
      : dimension === 'device'
        ? t('desktopDevices.device')
        : dimension === 'workspace'
          ? t('desktopDevices.workspace')
          : dimension === 'agent'
            ? t('desktopDevices.groupAgent')
            : dimension === 'origin'
              ? t('desktopDevices.groupOrigin')
              : t('desktopDevices.model');

  const renderTileContent = (item: MapItem, rect: MapRect) => {
    const showBoth = rect.width >= 88 && rect.height >= 42;
    const showTitleOnly = !showBoth && rect.width >= 54 && rect.height >= 24;
    if (!showBoth && !showTitleOnly) return null;
    return (
      <>
        <span className="pd-map-tile-title">{item.label}</span>
        {showBoth ? (
          <span className="pd-map-tile-meta">
            {formatMetric(item.row)}
            {item.subtitle ? ` · ${item.subtitle}` : ''}
          </span>
        ) : null}
      </>
    );
  };

  const renderTile = (item: MapItem, rect: MapRect, key: string, nested = false) => {
    const width = Math.max(2, rect.width - TILE_GAP);
    const height = Math.max(2, rect.height - TILE_GAP);
    const share = (item.weight / effectiveTotal) * 100;
    const label = `${item.label}${item.subtitle ? ` (${item.subtitle})` : ''} · ${formatMetric(item.row)} · ${share.toFixed(1)}%`;
    const isActive = activeKey === item.key;
    const style = {
      left: `${rect.x}px`,
      top: `${rect.y}px`,
      width: `${width}px`,
      height: `${height}px`,
      '--tile-color': item.color,
    } as CSSProperties;

    const commonProps = {
      className: `pd-map-tile${nested ? ' is-nested' : ''}${isActive ? ' is-active' : ''}`,
      style,
      'aria-label': label,
      title: label,
      onMouseEnter: () => setHoveredKey(item.key),
      onMouseLeave: () => setHoveredKey(prev => (prev === item.key ? null : prev)),
      onFocus: () => setHoveredKey(item.key),
      onBlur: () => setHoveredKey(prev => (prev === item.key ? null : prev)),
    };

    if (item.href) {
      return (
        <Link key={key} to={item.href} {...commonProps}>
          {renderTileContent(item, { ...rect, width, height })}
        </Link>
      );
    }
    return (
      <button
        key={key}
        type="button"
        {...commonProps}
        onClick={() => setPinnedKey(prev => (prev === item.key ? null : item.key))}
      >
        {renderTileContent(item, { ...rect, width, height })}
      </button>
    );
  };

  if (!rankedItems.length) {
    return <p className="pd-row-empty">{t('desktopDevices.noMatchingRows')}</p>;
  }

  return (
    <div className="pd-map-layout" data-testid="usage-map" data-refreshing={refreshing || undefined}>
      <div className="pd-map-main">
        <header className="pd-map-header">
          <div className="pd-map-title-group">
            <h3>{t('desktopDevices.usageMap')}</h3>
            <span className="pd-map-sub">
              {t('desktopDevices.mapSubtitle', {
                metric: metric === 'tokens' ? t('desktopDevices.tokens') : t('desktopDevices.cost'),
                colorBy: colorByLabel,
              })}
            </span>
          </div>
        </header>

        <div
          className="pd-map-stage"
          ref={stageRef}
          style={{ height: `${size.height}px` }}
          role="region"
          aria-label={t('desktopDevices.usageMap')}
        >
          {dimension === 'thread'
            ? outerThreads.map(({ root, rootItem, rect, nested }) => {
                if (!nested.length) {
                  return renderTile(rootItem, rect, root.key, false);
                }
                const groupW = Math.max(4, rect.width - TILE_GAP);
                const groupH = Math.max(4, rect.height - TILE_GAP);
                const isGroupActive = activeKey === rootItem.key;
                return (
                  <div
                    key={root.key}
                    className={`pd-map-group${isGroupActive ? ' is-active' : ''}`}
                    data-testid="usage-map-group"
                    style={{ left: `${rect.x}px`, top: `${rect.y}px`, width: `${groupW}px`, height: `${groupH}px` }}
                  >
                    {rootItem.href ? (
                      <Link
                        className="pd-map-group-head"
                        to={rootItem.href}
                        title={`${root.title} · ${formatMetric(root.total)}`}
                        onMouseEnter={() => setHoveredKey(rootItem.key)}
                        onMouseLeave={() => setHoveredKey(prev => (prev === rootItem.key ? null : prev))}
                        onFocus={() => setHoveredKey(rootItem.key)}
                        onBlur={() => setHoveredKey(prev => (prev === rootItem.key ? null : prev))}
                      >
                        <span className="pd-map-group-title">{root.title}</span>
                        <span className="pd-map-group-meta">
                          {formatMetric(root.total)} · {t('desktopDevices.inclDelegates', { count: root.descendantCount })}
                        </span>
                      </Link>
                    ) : (
                      <div className="pd-map-group-head">
                        <span className="pd-map-group-title">{root.title}</span>
                        <span className="pd-map-group-meta">{formatMetric(root.total)}</span>
                      </div>
                    )}
                    <div className="pd-map-group-body">
                      {nested.map(({ item, rect: innerRect }) => renderTile(item, innerRect, item.key, true))}
                    </div>
                  </div>
                );
              })
            : flatLayout.map(({ item, rect }) => renderTile(item, rect, item.key, false))}
        </div>

        <div className="pd-map-readout" role="status" aria-live="polite" data-testid="usage-map-readout">
          {activeItem ? (
            <>
              <span className="pd-map-readout-name">
                <i style={{ background: activeItem.color }} />
                <strong>{activeItem.label}</strong>
                {activeItem.subtitle ? <span className="pd-map-readout-sub">{activeItem.subtitle}</span> : null}
              </span>
              <span className="pd-map-readout-stats">
                <span>{t('desktopDevices.tokens')}: <b>{compact(activeItem.row.tokens)}</b></span>
                <span>{t('desktopDevices.cost')}: <b>{costLabel(activeItem.row)}</b></span>
                <span>{t('desktopDevices.turnsColumn')}: <b>{exact(activeItem.row.turns)}</b></span>
                <span>{t('desktopDevices.cacheHitRate')}: <b>{formatPercent(cacheHitRate(activeItem.row.cachedTokens, activeItem.row.inputTokens))}</b></span>
                <span>{((activeItem.weight / effectiveTotal) * 100).toFixed(1)}%</span>
                <CompositionBar row={activeItem.row} compactBar />
                {activeItem.href ? (
                  <Link className="pd-thread-open-link" to={activeItem.href}>
                    {t('desktopDevices.openThread')}<ArrowUpRight size={12} aria-hidden />
                  </Link>
                ) : null}
              </span>
            </>
          ) : (
            <span className="pd-map-readout-hint">{t('desktopDevices.mapHint')}</span>
          )}
        </div>

        {legend.length > 0 ? (
          <div className="pd-map-legend" aria-label={colorByLabel}>
            {legend.map(entry => (
              <span key={entry.key} className="pd-map-legend-item">
                <i style={{ background: entry.color }} />
                <span>{entry.label}</span>
              </span>
            ))}
          </div>
        ) : null}
      </div>

      <aside className="pd-map-ranked" aria-label={t('desktopDevices.topRanked')}>
        <header className="pd-map-header">
          <h3>{t('desktopDevices.topRanked')}</h3>
          <span className="pd-map-sub">{rankedItems.length}</span>
        </header>
        <ol className="pd-ranked-list">
          {rankedItems.slice(0, 14).map((item, idx) => {
            const pct = (item.weight / maxRanked) * 100;
            const isActive = activeKey === item.key;
            const rowContent = (
              <>
                <span className="pd-ranked-idx">{idx + 1}</span>
                <i className="pd-ranked-dot" style={{ background: item.color }} />
                <span className="pd-ranked-name">
                  <span className="pd-ranked-title">
                    {dimension === 'model' ? <MiddleName name={item.label} /> : item.label}
                  </span>
                  {item.subtitle ? <span className="pd-ranked-sub">{item.subtitle}</span> : null}
                </span>
                <span className="pd-ranked-track">
                  <i style={{ width: `${pct}%`, background: item.color }} />
                </span>
                <b className="pd-ranked-val">{formatMetric(item.row)}</b>
              </>
            );
            return (
              <li key={item.key} className={isActive ? 'is-active' : undefined}>
                {item.href ? (
                  <Link
                    className="pd-ranked-row"
                    to={item.href}
                    onMouseEnter={() => setHoveredKey(item.key)}
                    onMouseLeave={() => setHoveredKey(prev => (prev === item.key ? null : prev))}
                    onFocus={() => setHoveredKey(item.key)}
                    onBlur={() => setHoveredKey(prev => (prev === item.key ? null : prev))}
                  >
                    {rowContent}
                  </Link>
                ) : (
                  <button
                    type="button"
                    className="pd-ranked-row"
                    onClick={() => setPinnedKey(prev => (prev === item.key ? null : item.key))}
                    onMouseEnter={() => setHoveredKey(item.key)}
                    onMouseLeave={() => setHoveredKey(prev => (prev === item.key ? null : prev))}
                    onFocus={() => setHoveredKey(item.key)}
                    onBlur={() => setHoveredKey(prev => (prev === item.key ? null : prev))}
                  >
                    {rowContent}
                  </button>
                )}
              </li>
            );
          })}
        </ol>
      </aside>
    </div>
  );
}
