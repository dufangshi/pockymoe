import { Code2 } from 'lucide-react';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { useVsCodeTunnelName, vsCodeTunnelUrl } from '../lib/vscodeTunnel';

/**
 * "Open in VS Code" among a thread's tools: the folder in the official VS Code
 * on vscode.dev, through the device's Remote Tunnel, in a new tab. Nothing is
 * embedded and nothing goes through Pockymoe. Only the device's owner sees it,
 * and only while the tunnel runs: the tunnel is an optional device component,
 * so a greyed control would sit in every owner's tools who never set it up
 * (docs/vscode.md, docs/ui-principles.md §3).
 */
export function VsCodeOpenLink({ deviceId, folder, owner }: { deviceId: string | null; folder: string | null | undefined; owner: boolean }) {
  useI18n();
  const name = useVsCodeTunnelName(deviceId, owner);
  if (!name || !folder) return null;
  return (
    <a href={vsCodeTunnelUrl(name, folder)} target="_blank" rel="noopener noreferrer" data-testid="vscode-open"
      aria-label={translate('vscode.openInVsCode')} title={translate('vscode.openInVsCodeTitle', { value1: folder })}>
      <Code2 data-icon="vscode" />
    </a>
  );
}
