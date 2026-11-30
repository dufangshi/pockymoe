// "Sandbox · Acme" on an org sandbox in the assignee's device list and on its
// page; while its setup waits for them, "Finish setup" follows, in the same
// places "Finish protection" appears for a new device (design §4.3, §6).
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { Box } from 'lucide-react';
import { Link } from 'react-router-dom';
import { devicePageHref } from '../../lib/devicesRoute';
import { useMySandboxes } from '../../lib/sandboxSetup';
import { FinishSetupButton } from './SandboxPanel';

export const sandboxDeviceLabel = (orgName: string) => translate('sandboxes.deviceLabel', { org: orgName });

export function SandboxDeviceLabel({ device, onSandboxTab = false, compact = false }: {
  device: { id: string; sandbox?: { sandboxId: string; orgName: string } | null | undefined };
  /** On the Sandbox tab the panel carries the setup button itself. */
  onSandboxTab?: boolean;
  compact?: boolean;
}) {
  useI18n();
  const { sandboxes } = useMySandboxes(!!device.sandbox);
  if (!device.sandbox) return null;
  const mine = sandboxes.find((s) => s.view.id === device.sandbox!.sandboxId);
  return <span className="sandbox-device-label" data-compact={compact || undefined} data-testid="sandbox-device-label">
    <Link to={devicePageHref(device.id, 'sandbox')} className="sandbox-device-label-link"><Box size={12} aria-hidden />{sandboxDeviceLabel(device.sandbox.orgName)}</Link>
    {mine?.setup && !onSandboxTab ? <FinishSetupButton compact data={{ view: mine.view, provisioner: mine.provisioner }} /> : null}
  </span>;
}
