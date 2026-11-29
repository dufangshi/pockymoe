import { CloneRepository } from './RepositoryActions';
import { ReviewSettings } from './review/ReviewSettings';
import { useEffect, useRef, useState } from 'react';
import { useLocation } from 'react-router-dom';
import { RefreshCw } from 'lucide-react';
import { Select, ErrorMark } from '@pockymoe/thread-ui';
import { useI18n } from '@pockymoe/thread-ui/i18n';
import { request, relayModeActive } from '../../../lib/api';
import { relayDeviceIdFromPath } from '../../../lib/relayRoutes';
import { useDeviceResource } from '../../../lib/useDeviceResource';
import { SettingsSkeleton } from '../../SettingsSkeleton';
import { sourceRoot, type SourceSettings } from './api';
import { prText as t } from './text';
import './pr.css';
const EMPTY_SETTINGS: SourceSettings = { hosts: [], writingInstructions: '' };
/** `deviceId` names the device whose settings show (a device page passes it); without it the route's device. */
export function SourceControlSettings({ deviceId: explicitDeviceId }: { deviceId?: string | null } = {}) {
  useI18n();const {pathname}=useLocation();const deviceId=explicitDeviceId!==undefined?explicitDeviceId:relayDeviceIdFromPath(pathname);
  if(relayModeActive()&&!deviceId)return <p>{t('chooseDevice')}</p>;
  return <Settings key={deviceId ?? 'local'} deviceId={deviceId ?? null} apiRoot={sourceRoot(deviceId)}/>;
}
function Settings({deviceId,apiRoot}:{deviceId:string|null;apiRoot:string}) {
  const resource=useDeviceResource<SourceSettings>(deviceId,'source-control/settings',()=>request<SourceSettings>(`${apiRoot}/source-control/settings`));
  const settings=resource.data??EMPTY_SETTINGS;
  const [instructions,setInstructions]=useState(()=>resource.data?.writingInstructions??'');
  const instructionsDirty=useRef(false);
  const [host,setHost]=useState('github.com');const [kind,setKind]=useState('github');const [token,setToken]=useState('');const [actionError,setActionError]=useState('');const [saved,setSaved]=useState(false);const [busy,setBusy]=useState(false);
  useEffect(()=>{if(resource.data&&!instructionsDirty.current)setInstructions(resource.data.writingInstructions);},[resource.data]);
  const error=actionError||(resource.error?String(resource.error):'');
  const load=async()=>{setBusy(true);setActionError('');try{const v=await request<SourceSettings>(`${apiRoot}/source-control/scan`,{method:'POST',body:'{}'});resource.set(v);if(!instructionsDirty.current)setInstructions(v.writingInstructions);}catch(e){setActionError(String(e));}finally{setBusy(false);}};
  const save=async(input:Record<string,unknown>)=>{setBusy(true);setActionError('');setSaved(false);try{const next=await request<SourceSettings>(`${apiRoot}/source-control/settings`,{method:'PUT',body:JSON.stringify(input)});resource.set(next);if('writingInstructions' in input){instructionsDirty.current=false;setInstructions(next.writingInstructions);}setToken('');setSaved(true);}catch(e){setActionError(String(e));}finally{setBusy(false);}};
  return <section className="pr-panel" aria-label={t('sourceControl')}>
    <div className="pr-toolbar"><strong>{t('sourceControl')}</strong><button type="button" aria-label={t('refresh')} disabled={busy} onClick={()=>{void load();}}><RefreshCw size={16}/></button></div>
    {error&&<ErrorMark message={error}/>}{saved&&<p role="status">{t('saved')}</p>}
    {resource.loading&&!resource.data?<SettingsSkeleton rows={3}/>:<>
    <ul>{settings.hosts.map(h=><li key={h.host}><span>{h.host} · {h.authenticated===undefined?(h.hasToken?t('configured'):t('cli')):(h.authenticated?t('signedIn'):t('signedOut'))}</span><label className="pr-checkbox"><input type="checkbox" checked={h.enabled} disabled={busy} onChange={e=>{void save({host:h.host,kind:h.kind,enabled:e.target.checked});}}/>{t('enabled')}</label></li>)}</ul>
    <form className="pr-form" onSubmit={e=>{e.preventDefault();void save({host,kind,...(token?{token}:{})});}}>
      <label>{t('host')}<input required value={host} onChange={e=>setHost(e.target.value)}/></label>
      <label>{t('kind')}<Select value={kind} onValueChange={setKind} options={[{value:'github',label:'GitHub'},{value:'gitlab',label:'GitLab'},{value:'forgejo',label:'Forgejo / Gitea'}]}/></label>
      <label>{t('token')}<input type="password" autoComplete="new-password" value={token} onChange={e=>setToken(e.target.value)}/></label><p className="settings-note">{t('secretHint')}</p><button className="pr-primary" disabled={busy||!host.trim()}>{t('save')}</button>
    </form>
    <CloneRepository apiRoot={apiRoot}/>
    <label>{t('generationSource')}<Select value={settings.generation?.source||'auto'} onValueChange={source=>{void save({generation:{...settings.generation,source}});}} options={[{value:'auto',label:t('automatic')},{value:'codex',label:'Codex'},{value:'claude',label:'Claude'}]}/></label>
    <form className="pr-form" onSubmit={e=>{e.preventDefault();void save({writingInstructions:instructions});}}><label>{t('instructions')}<textarea value={instructions} onChange={e=>{instructionsDirty.current=true;setInstructions(e.target.value);}}/></label><p className="settings-note">{t('instructionsHint')}</p><button className="pr-primary" disabled={busy||instructions===settings.writingInstructions}>{t('save')}</button></form>
    {settings.review&&<ReviewSettings apiRoot={apiRoot} value={settings.review} busy={busy} save={save}/>}
    </>}
  </section>;
}
