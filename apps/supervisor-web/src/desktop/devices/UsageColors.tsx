import { createContext, useContext, type ReactNode } from 'react';
import { categoryColor, familyColor, fixedEntityColor, originColor, type DeviceMetrics } from './model';
import { normalizeModelName } from './usage';

const Colors = createContext<{ devices: string[]; models: string[]; agents: string[]; workspaces: string[] }>({
  devices: [],
  models: [],
  agents: [],
  workspaces: [],
});

export function UsageColors({ deviceIds, metrics, children }: { deviceIds: string[]; metrics: Record<string, DeviceMetrics>; children: ReactNode }) {
  // All-time, unfiltered summaries form the stable entity inventory across ranges and filters.
  const summaries = deviceIds.flatMap(id => Object.values(metrics[id]?.summaries ?? {}).filter((s): s is NonNullable<typeof s> => Boolean(s)));
  const models = summaries.flatMap(summary => [
    ...summary.byModel.map(row => normalizeModelName(row.model)),
    ...(summary.byThread?.flatMap(t => t.models.map(m => normalizeModelName(m.model))) ?? []),
  ]);
  const agents = summaries.flatMap(summary => summary.byAgent?.map(row => row.agent) ?? []);
  const workspaces = deviceIds.flatMap(id =>
    Object.values(metrics[id]?.summaries ?? {})
      .filter((s): s is NonNullable<typeof s> => Boolean(s))
      .flatMap(summary => summary.byWorkspace.map(row => `${id}:${row.workspaceId}`)),
  );
  return (
    <Colors.Provider value={{ devices: deviceIds, models: [...models, 'unknown'], agents, workspaces }}>
      {children}
    </Colors.Provider>
  );
}

// eslint-disable-next-line react-refresh/only-export-components
export function useUsageColors(fallbackDevices: string[] = [], fallbackModels: string[] = [], fallbackAgents: string[] = [], fallbackWorkspaces: string[] = []) {
  const inventory = useContext(Colors);
  const devices = inventory.devices.length ? inventory.devices : fallbackDevices;
  const models = inventory.models.length ? inventory.models : fallbackModels;
  const agents = inventory.agents.length ? inventory.agents : fallbackAgents;
  const workspaces = inventory.workspaces.length ? inventory.workspaces : fallbackWorkspaces;
  return {
    deviceColor: (id: string) => (id === '__other__' ? 'var(--usage-other)' : categoryColor(id, devices)),
    usageColor: (id: string) => (id === '__other__' ? 'var(--usage-other)' : categoryColor(id, models)),
    chartModelColor: (id: string) => fixedEntityColor(id, models),
    familyColor,
    originColor,
    agentColor: (id: string) => fixedEntityColor(id, agents),
    workspaceColor: (id: string) => fixedEntityColor(id, workspaces),
    modelInventory: models,
  };
}
