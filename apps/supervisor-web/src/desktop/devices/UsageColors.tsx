import { createContext, useContext, useMemo, type ReactNode } from 'react';
import {
  entityColor,
  familyColor,
  originColor,
  OTHER_ENTITY_IDS,
  type DeviceMetrics,
  type StatsSummary,
} from './model';
import { normalizeModelName } from './usage';

export interface UsageColorInventory {
  devices: readonly string[];
  models: readonly string[];
  agents: readonly string[];
  workspaces: readonly string[];
  threads: readonly string[];
}

const EMPTY_INVENTORY: UsageColorInventory = {
  devices: [],
  models: [],
  agents: [],
  workspaces: [],
  threads: [],
};

const Colors = createContext<UsageColorInventory>(EMPTY_INVENTORY);

const RANGE_WIDTH_RANK: Record<string, number> = {
  all: 6,
  '30d': 5,
  '7d': 4,
  '24h': 3,
  today: 2,
  '1h': 1,
};

function summarySpanRank(key: string, summary: StatsSummary): number {
  if (key === 'all' || summary.range === 'all') return Number.MAX_SAFE_INTEGER;
  if (summary.window?.start && summary.window?.end) {
    const span = Date.parse(summary.window.end) - Date.parse(summary.window.start);
    if (Number.isFinite(span) && span > 0) return span;
  }
  return (RANGE_WIDTH_RANK[key] ?? RANGE_WIDTH_RANK[summary.range] ?? 0) * 1000;
}

/** Pick one widest unfiltered summary per device (`all` preferred) so window switches never reshuffle colour slots. */
function pickBaselineSummary(summaries: Partial<Record<string, StatsSummary>> | undefined): StatsSummary | undefined {
  if (!summaries) return undefined;
  if (summaries.all) return summaries.all;
  let best: StatsSummary | undefined;
  let bestRank = -1;
  let bestTokens = -1;
  for (const [key, summary] of Object.entries(summaries)) {
    if (!summary) continue;
    const rank = summarySpanRank(key, summary);
    const tokens = summary.totals.tokens ?? (summary.totals.inputTokens + summary.totals.outputTokens);
    if (rank > bestRank || (rank === bestRank && tokens > bestTokens)) {
      best = summary;
      bestRank = rank;
      bestTokens = tokens;
    }
  }
  return best;
}

function addWeight(map: Map<string, number>, id: string, weight: number) {
  if (!id || OTHER_ENTITY_IDS.has(id)) return;
  const safe = Number.isFinite(weight) && weight > 0 ? weight : 0;
  map.set(id, (map.get(id) ?? 0) + safe);
}

function ensurePresent(map: Map<string, number>, id: string) {
  if (!id || OTHER_ENTITY_IDS.has(id) || map.has(id)) return;
  map.set(id, 0);
}

function rankByUsage(map: Map<string, number>): string[] {
  return [...map.entries()]
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .map(([id]) => id);
}

/**
 * Build stable all-time usage-ordered inventories across all account devices.
 * Heavy all-time entities take the primary palette slots first, regardless of
 * alphabet, and keep the same slot when the selected window or metric changes.
 */
export function buildUsageColorInventory(
  deviceIds: readonly string[],
  metrics: Record<string, DeviceMetrics>,
): UsageColorInventory {
  const deviceWeights = new Map<string, number>();
  const modelWeights = new Map<string, number>();
  const agentWeights = new Map<string, number>();
  const workspaceWeights = new Map<string, number>();
  const threadWeights = new Map<string, number>();

  const allDeviceIds = [...new Set([...deviceIds, ...Object.keys(metrics)])];

  for (const id of allDeviceIds) {
    ensurePresent(deviceWeights, id);
    const summaries = metrics[id]?.summaries;
    const baseline = pickBaselineSummary(summaries);
    if (baseline) {
      const devTokens = baseline.totals.tokens ?? (baseline.totals.inputTokens + baseline.totals.outputTokens);
      addWeight(deviceWeights, id, devTokens);
      for (const row of baseline.byModel) {
        addWeight(modelWeights, normalizeModelName(row.model), row.tokens);
      }
      for (const row of baseline.byAgent ?? []) {
        addWeight(agentWeights, row.agent, row.tokens);
      }
      for (const row of baseline.byWorkspace) {
        addWeight(workspaceWeights, `${id}:${row.workspaceId}`, row.tokens);
      }
      for (const row of baseline.byThread ?? []) {
        if (!row.deleted && !row.isOthers) {
          addWeight(threadWeights, `${id}:${row.threadId}`, row.tokens);
        }
        for (const m of row.models) {
          ensurePresent(modelWeights, normalizeModelName(m.model));
        }
      }
    }
    // Register entities seen only in shorter cached windows without disturbing all-time weights.
    for (const summary of Object.values(summaries ?? {})) {
      if (!summary || summary === baseline) continue;
      for (const row of summary.byModel) ensurePresent(modelWeights, normalizeModelName(row.model));
      for (const row of summary.byAgent ?? []) ensurePresent(agentWeights, row.agent);
      for (const row of summary.byWorkspace) ensurePresent(workspaceWeights, `${id}:${row.workspaceId}`);
      for (const row of summary.byThread ?? []) {
        if (!row.deleted && !row.isOthers) ensurePresent(threadWeights, `${id}:${row.threadId}`);
        for (const m of row.models) ensurePresent(modelWeights, normalizeModelName(m.model));
      }
    }
  }

  return {
    devices: rankByUsage(deviceWeights),
    models: rankByUsage(modelWeights),
    agents: rankByUsage(agentWeights),
    workspaces: rankByUsage(workspaceWeights),
    threads: rankByUsage(threadWeights),
  };
}

export function UsageColors({ deviceIds, metrics, children }: { deviceIds: string[]; metrics: Record<string, DeviceMetrics>; children: ReactNode }) {
  const inventory = useMemo(() => buildUsageColorInventory(deviceIds, metrics), [deviceIds, metrics]);
  return <Colors.Provider value={inventory}>{children}</Colors.Provider>;
}

function mergeInventory(primary: readonly string[], fallback: readonly string[]): readonly string[] {
  if (!fallback.length) return primary;
  if (!primary.length) return fallback;
  return [...primary, ...fallback];
}

// eslint-disable-next-line react-refresh/only-export-components
export function useUsageColors(
  fallbackDevices: readonly string[] = [],
  fallbackModels: readonly string[] = [],
  fallbackAgents: readonly string[] = [],
  fallbackWorkspaces: readonly string[] = [],
  fallbackThreads: readonly string[] = [],
) {
  const inventory = useContext(Colors);
  const devFallbackKey = fallbackDevices.join('\0');
  const modelFallbackKey = fallbackModels.join('\0');
  const agentFallbackKey = fallbackAgents.join('\0');
  const wsFallbackKey = fallbackWorkspaces.join('\0');
  const threadFallbackKey = fallbackThreads.join('\0');

  return useMemo(() => {
    const devices = mergeInventory(inventory.devices, fallbackDevices);
    const models = mergeInventory(inventory.models, fallbackModels);
    const agents = mergeInventory(inventory.agents, fallbackAgents);
    const workspaces = mergeInventory(inventory.workspaces, fallbackWorkspaces);
    const threads = mergeInventory(inventory.threads, fallbackThreads);
    const modelColor = (id: string) => entityColor(id, models);
    return {
      deviceColor: (id: string) => entityColor(id, devices),
      modelColor,
      usageColor: modelColor,
      familyColor,
      originColor,
      agentColor: (id: string) => entityColor(id, agents),
      workspaceColor: (id: string) => entityColor(id, workspaces),
      threadColor: (id: string) => entityColor(id, threads),
      modelInventory: models,
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [inventory, devFallbackKey, modelFallbackKey, agentFallbackKey, wsFallbackKey, threadFallbackKey]);
}
