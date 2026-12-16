import { useEffect, useRef } from 'react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { AuthCard, AuthShell } from './AuthUi';

export function SessionReconnect({ error, retry }: { error: string; retry: () => void }) {
  useI18n();
  const latest = useRef(retry);
  latest.current = retry;
  useEffect(() => {
    const resume = () => { if (!document.hidden) latest.current(); };
    const timer = window.setTimeout(resume, 5000);
    window.addEventListener('online', resume);
    document.addEventListener('visibilitychange', resume);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener('online', resume);
      document.removeEventListener('visibilitychange', resume);
    };
  }, []);
  return <AuthShell><AuthCard title={translate('auth.connectionDownShort')}>
    <div role="status" className="flex items-center gap-2 text-sm text-[var(--theme-fg-muted)]">
      {translate('auth.sessionCheckingFailed')}<ErrorMark message={error} />
    </div>
    <button className="relay-button-primary auth-submit h-11 w-full" type="button" onClick={retry}>{translate('auth.retryConnection')}</button>
  </AuthCard></AuthShell>;
}
