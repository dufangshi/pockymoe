import { useEffect, useState } from 'react';
import { ArrowLeft, Globe, Network, RotateCw } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { threadFileLabel } from '../lib/threadFilesI18n';
import { EmbeddedPreview } from './EmbeddedPreview';
import { loadPortMappings, type PortMapping } from '../lib/portPreview';

export interface SitePreviewControls {
  managerOpen: boolean;
  manage(): void;
}

export function SitePreview({ deviceId, manage, managerOpen }: SitePreviewControls & { deviceId: string }) {
  const { locale } = useI18n();
  const label = threadFileLabel(locale);
  const [sites, setSites] = useState<PortMapping[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [reload, setReload] = useState(0);
  useEffect(() => {
    if (managerOpen) return;
    const controller = new AbortController();
    setError(null);
    setSites(null);
    void loadPortMappings(deviceId, controller.signal).then(([list, config]) => {
      if (controller.signal.aborted) return;
      if (!config.available) { setError(translate('devices.portPreviewsAreNotConfiguredOnThis')); return; }
      setSites(list.mappings);
      setSelected(current => list.mappings.some(site => site.id === current) ? current : null);
    }).catch(cause => {
      if (!controller.signal.aborted) setError(cause instanceof Error ? cause.message : translate('devices.couldNotLoadPortMappings'));
    });
    return () => controller.abort();
  }, [deviceId, managerOpen, attempt]);
  const current = sites?.find(site => site.id === selected);
  const refresh = label('Refresh');
  const name = (site: PortMapping) => `${site.label || '127.0.0.1'} · ${site.port}`;
  return <div className="site-preview">
    <div className="artifact-bar">
      {current && <button type="button" title={label('Change site')} aria-label={label('Change site')} onClick={() => setSelected(null)}><ArrowLeft /></button>}
      <strong>{current ? name(current) : label('Web preview')}</strong>
      <button type="button" title={refresh} aria-label={refresh} onClick={() => current ? setReload(value => value + 1) : setAttempt(value => value + 1)}><RotateCw /></button>
      <button type="button" onClick={manage}><Network />{translate('devices.portMappings')}</button>
    </div>
    {current ? <EmbeddedPreview key={`${current.id}:${reload}`} className="site-frame" deviceId={deviceId} mappingId={current.id} title={name(current)} />
      : <div className="site-choices">
        {error ? <ErrorMark message={error} onRetry={() => setAttempt(value => value + 1)} />
          : !sites ? <p role="status">{translate('devices.loadingPortMappings')}</p>
          : !sites.length ? <p>{translate('devices.noEnabledPorts')}</p>
          : sites.map(site => <button key={site.id} type="button" onClick={() => setSelected(site.id)}><Globe />{name(site)}</button>)}
        <p>{label('If embedding is blocked, open in a new tab from Port mappings.')}</p>
      </div>}
  </div>;
}
