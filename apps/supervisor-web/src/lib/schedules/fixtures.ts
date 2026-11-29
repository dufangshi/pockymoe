/** Test fixtures for the Schedules view. */
import type { DeviceAutomationDto } from '@pockymoe/shared';

export function automation(id: string, overrides: Partial<DeviceAutomationDto> = {}): DeviceAutomationDto {
  return {
    id, threadId: `t-${id}`, sourceKind: 'supervisor',
    definition: { name: `Rule ${id}`, trigger: { kind: 'cron', expression: '0 9 * * *', timeZone: 'Europe/Berlin' }, action: { kind: 'prompt', text: 'secret prompt' } },
    state: 'enabled', nextRunAt: '2030-01-01T08:00:00.000Z', createdAt: '2026-01-01T00:00:00Z', updatedAt: '2026-01-01T00:00:00Z',
    pendingCount: 0, missedCount: 0, error: null,
    thread: { id: `t-${id}`, title: `Thread ${id}`, workspaceId: 'w', workspaceLabel: 'repo', closed: false },
    lastRun: null, upcomingRuns: ['2030-01-01T08:00:00.000Z', '2030-01-02T08:00:00.000Z', '2030-01-03T08:00:00.000Z'],
    ...overrides,
  };
}
