import type { WebPanelContribution } from '@pockymoe/thread-ui';

/**
 * The web panels a thread's dock offers. `panels` already follow the plugin
 * switches (device and this thread). Desktop only: on a phone the dock is a
 * full view and the file browser stays the tool. Owner only, like terminals:
 * a panel serves a local application that can be a shell (VS Code has one),
 * and it opens through the Relay's preview gateway.
 */
export function visibleWebPanels({ panels, phone, owner, relayDevice }: {
  panels: WebPanelContribution[];
  phone: boolean;
  owner: boolean;
  relayDevice: boolean;
}): WebPanelContribution[] {
  return phone || !owner || !relayDevice ? [] : panels;
}

export const webPanelView = (panel: Pick<WebPanelContribution, 'pluginId' | 'id'>) => `panel:${panel.pluginId}:${panel.id}` as const;
