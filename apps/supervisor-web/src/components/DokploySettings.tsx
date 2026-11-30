import { useCallback, useEffect, useState } from 'react';
import { ChevronRight, Download, Plus, RefreshCw } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { WorkspaceDto } from '@pockymoe/shared';
import { deviceRequest, relayModeActive } from '../lib/api';
import type { OrgSummary } from '../lib/orgApi';
import { DesignateProvisionerDialog, useAdminOrgs } from './sandboxes/SandboxDialogs';
import { useSettingsDevice } from '../lib/settingsDevice';
import {
  createEnvironment,
  pullDokployImage,
  servesEnvironments,
  testEnvironmentConnection,
  type CreateEnvironmentInput,
  type EnvironmentConnectionDto,
  type EnvironmentDto,
} from '../lib/environmentApi';
import { environmentText as t } from '../lib/environmentI18n';
import { EnvironmentRequests } from './environments/EnvironmentRequests';
import { ConnectionEditor } from './environments/ConnectionEditor';
import { BudgetEditor } from './environments/BudgetEditor';
import { EnvironmentCard } from './environments/EnvironmentCard';
import { EnvironmentConfirmation } from './environments/EnvironmentConfirmation';
import { CreateEnvironmentDialog, type WorkspaceChoice } from './environments/CreateEnvironmentDialog';
import { DokployStatusCard, useDokployStatus } from './environments/DokployStatusCard';
import { OneClickConnectDialog } from './environments/OneClickConnectDialog';
import { environmentError, gibValue, useEnvironmentSnapshot } from './environments/model';
import { SectionHeading, Tag, useThreadTitles } from './environments/ui';
import { SettingsSkeleton } from './SettingsSkeleton';
import './environments/environments.css';

/** `deviceId` names the device (null: this Supervisor). Without it the panel follows
 *  the page's device or the one chosen in the settings window, never a remembered one. */
export function DokploySettings({ deviceId: explicitDeviceId }: { deviceId?: string | null } = {}) {
  useI18n();
  const { deviceId, missing } = useSettingsDevice(explicitDeviceId);
  if (missing) return null;
  return <DeviceEnvironmentSettings key={deviceId ?? 'local'} deviceId={deviceId} />;
}

/** Destroyed environments stay listed (their records are retained) after the live ones. */
const byLiveness = (a: EnvironmentDto, b: EnvironmentDto) =>
  Number(a.state === 'destroyed') - Number(b.state === 'destroyed') ||
  b.updatedAt.localeCompare(a.updatedAt);

function DeviceEnvironmentSettings({ deviceId }: { deviceId: string | null }) {
  const { t: tr } = useI18n();
  const { snapshot, setSnapshot, loading, refreshing, error, refresh } = useEnvironmentSnapshot(deviceId);
  const onJobSettled = useCallback(() => {
    void refresh();
  }, [refresh]);
  const {
    status: dokployStatus,
    setStatus: setDokployStatus,
    refreshing: statusRefreshing,
    error: statusError,
    refresh: refreshStatus,
  } = useDokployStatus(deviceId, onJobSettled);

  const [connectOpen, setConnectOpen] = useState(false);
  const [createOpen, setCreateOpen] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [editing, setEditing] = useState<EnvironmentConnectionDto | 'new' | null>(null);
  const [editBudget, setEditBudget] = useState(false);
  const [pullConfirm, setPullConfirm] = useState(false);
  const [pullBusy, setPullBusy] = useState(false);
  const [pullError, setPullError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [workspaces, setWorkspaces] = useState<WorkspaceChoice[]>([]);

  useEffect(() => {
    if (!createOpen) return;
    const controller = new AbortController();
    deviceRequest<WorkspaceDto[]>(deviceId, 'api/workspaces', {
      cache: 'no-store',
      signal: controller.signal,
    })
      .then(list => {
        if (!controller.signal.aborted) {
          setWorkspaces(
            (list ?? []).map(ws => ({
              id: ws.id,
              label: ws.label || ws.absPath,
              absPath: ws.absPath,
            })),
          );
        }
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [createOpen, deviceId]);

  const environments = snapshot?.environments.slice().sort(byLiveness) ?? [];
  // An org admin's own relay device can provision that org's sandboxes (docs/sandboxes.md#web).
  const adminOrgs = useAdminOrgs(!!deviceId && relayModeActive());
  const [designating, setDesignating] = useState<EnvironmentConnectionDto | null>(null);
  // Thread environments use only connections that serve them; the Advanced list
  // shows every connection so sandbox ones can be edited and designated.
  const allConnections = snapshot?.connections ?? [];
  const environmentConnections = allConnections.filter(servesEnvironments);
  const configuredConnections = environmentConnections.filter(c => c.configured);
  const running = environments.filter(env => env.state === 'running' || env.state === 'starting').length;
  const budget = snapshot?.budget;
  const threadTitles = useThreadTitles(deviceId, environments.length > 0);
  const jobRunning = dokployStatus?.job?.state === 'running';

  const handleCreate = async (input: CreateEnvironmentInput) => {
    const created = await createEnvironment(input, deviceId);
    setSnapshot(current =>
      current && {
        ...current,
        environments: [created, ...current.environments.filter(env => env.id !== created.id)],
      },
    );
    setCreateOpen(false);
    setSaved(true);
  };

  const handlePullImage = async () => {
    if (pullBusy || jobRunning) return;
    setPullBusy(true);
    setPullError(null);
    try {
      const job = await pullDokployImage(dokployStatus?.defaultImage, deviceId);
      setDokployStatus(current => (current ? { ...current, job } : current));
      setPullConfirm(false);
    } catch (cause) {
      setPullError(environmentError(cause, 'operationFailed'));
    } finally {
      setPullBusy(false);
    }
  };

  const refreshAll = () => {
    void refresh();
    void refreshStatus();
  };

  return (
    <div className="env-settings" data-testid="dokploy-settings">
      {!snapshot && (
        loading ? (
          <SettingsSkeleton rows={3} label={t('loading')} />
        ) : (
          <div className="env-toolbar">
            {error && (
              <ErrorMark
                message={error}
                onRetry={refreshAll}
                kind={error === t('unsupported') || error === t('forbidden') ? 'unavailable' : 'error'}
              />
            )}
          </div>
        )
      )}

      {snapshot && (
        <DokployStatusCard
          status={dokployStatus}
          refreshing={refreshing || statusRefreshing}
          error={statusError}
          deviceId={deviceId}
          refreshControl={
            <button
              type="button"
              className="env-icon-button"
              aria-label={t('refresh')}
              title={t('refresh')}
              disabled={refreshing || statusRefreshing}
              onClick={refreshAll}
            >
              <RefreshCw
                aria-hidden="true"
                className={refreshing || statusRefreshing ? 'request-spin' : undefined}
              />
            </button>
          }
          onRefresh={refreshAll}
          onOpenConnect={() => setConnectOpen(true)}
          onJobStarted={job => setDokployStatus(current => (current ? { ...current, job } : current))}
        />
      )}

      <EnvironmentRequests
        deviceId={deviceId}
        hideWhenEmpty
        onChanged={refreshAll}
        environments={snapshot?.environments}
      />

      {snapshot && budget && (
        <>
          <section className="env-section" aria-label={t('environments')}>
            <SectionHeading
              title={t('environments')}
              count={environments.filter(env => env.state !== 'destroyed').length}
            >
              {saved && (
                <span role="status" className="env-ok">
                  {t('saved')}
                </span>
              )}
              {error && (
                <ErrorMark
                  message={error}
                  onRetry={refreshAll}
                  kind={error === t('unsupported') || error === t('forbidden') ? 'unavailable' : 'error'}
                />
              )}
              <button
                type="button"
                className="env-button is-primary"
                disabled={configuredConnections.length === 0}
                onClick={() => setCreateOpen(true)}
              >
                <Plus aria-hidden="true" />
                {t('newEnvironment')}
              </button>
            </SectionHeading>
            {!environments.length ? (
              <p className="env-empty">{tr('environments.list.emptySimple')}</p>
            ) : (
              <div className="env-group env-list">
                {environments.map(env => (
                  <EnvironmentCard
                    key={env.id}
                    environment={env}
                    deviceId={deviceId}
                    threadTitle={env.threadId ? threadTitles[env.threadId] : undefined}
                    connection={snapshot.connections.find(c => c.id === env.connectionId)}
                    onUpdate={next =>
                      setSnapshot(
                        current =>
                          current && {
                            ...current,
                            environments: current.environments.map(value =>
                              value.id === next.id ? next : value,
                            ),
                          },
                      )
                    }
                  />
                ))}
              </div>
            )}
          </section>

          <section className="env-advanced" data-testid="env-advanced-settings">
            <button
              type="button"
              className="env-advanced-summary"
              aria-expanded={advancedOpen}
              onClick={() => setAdvancedOpen(open => !open)}
            >
              <ChevronRight aria-hidden="true" />
              <span className="env-advanced-titles">
                <strong>{tr('environments.advanced.heading')}</strong>
                <span className="env-dim">{tr('environments.advanced.summary')}</span>
              </span>
            </button>
            {advancedOpen && (
              <div className="env-advanced-body">
              {dokployStatus && (
                <section className="env-section" aria-label={tr('environments.advanced.imageLabel')}>
                  <SectionHeading title={tr('environments.advanced.imageLabel')}>
                    <button
                      type="button"
                      className="env-button"
                      disabled={pullBusy || jobRunning || !dokployStatus.dockerAvailable}
                      onClick={() => {
                        setPullError(null);
                        setPullConfirm(true);
                      }}
                    >
                      <Download aria-hidden="true" />
                      {pullBusy
                        ? tr('environments.advanced.pulling')
                        : tr('environments.advanced.pullImage')}
                    </button>
                  </SectionHeading>
                  <div className="env-group">
                    <div className="env-item-head">
                      <span className="env-row-main">
                        <code className="env-row-title">{dokployStatus.defaultImage}</code>
                        <span className="env-row-meta">
                          <span>{dokployStatus.pullImageCommand}</span>
                        </span>
                      </span>
                      <Tag tone={dokployStatus.defaultImagePulled ? 'success' : 'warning'}>
                        {tr(
                          dokployStatus.defaultImagePulled
                            ? 'environments.advanced.imagePulled'
                            : 'environments.advanced.imageNotPulled',
                        )}
                      </Tag>
                    </div>
                  </div>
                </section>
              )}

              <section className="env-section" aria-label={t('connections')}>
                <SectionHeading title={t('connections')} count={allConnections.length}>
                  <button
                    type="button"
                    className="env-button"
                    aria-label={t('addConnection')}
                    title={tr('environments.advanced.addManual')}
                    onClick={() => setEditing('new')}
                  >
                    <Plus aria-hidden="true" />
                    {t('add')}
                  </button>
                </SectionHeading>
                {!allConnections.length ? (
                  <p className="env-empty">{t('noConnections')}</p>
                ) : (
                  <div className="env-group env-list">
                    {allConnections.map(connection => (
                      <ConnectionRow
                        key={connection.id}
                        connection={connection}
                        deviceId={deviceId}
                        onEdit={() => setEditing(connection)}
                        sandboxOrgs={adminOrgs}
                        onDesignate={() => setDesignating(connection)}
                      />
                    ))}
                  </div>
                )}
              </section>

              <section className="env-section" aria-label={t('budget')}>
                <SectionHeading title={t('budget')}>
                  <button
                    type="button"
                    className="env-button"
                    onClick={() => setEditBudget(true)}
                  >
                    {t('editBudget')}
                  </button>
                </SectionHeading>
                <div className="env-group">
                  <dl className="env-stats">
                    <div>
                      <dt>{t('concurrent')}</dt>
                      <dd>
                        <b>{formatNumber(running)}</b>
                        <span> / {formatNumber(budget.maxRunning)}</span>
                        <small>{t('runningNow')}</small>
                      </dd>
                    </div>
                    <div>
                      <dt>{t('cpuShort')}</dt>
                      <dd>
                        <b>{t('coresUnit', { n: formatNumber(budget.maxCpu) })}</b>
                        <small>
                          {t('reserved')} {t('coresUnit', { n: formatNumber(budget.reservedCpu) })}
                        </small>
                      </dd>
                    </div>
                    <div>
                      <dt>{t('memoryShort')}</dt>
                      <dd>
                        <b>{t('gibUnit', { n: formatNumber(gibValue(budget.maxMemoryBytes)) })}</b>
                        <small>
                          {t('reserved')}{' '}
                          {t('gibUnit', { n: formatNumber(gibValue(budget.reservedMemoryBytes)) })}
                        </small>
                      </dd>
                    </div>
                  </dl>
                  <p className="env-group-note">{t('budgetHint')}</p>
                </div>
              </section>
            </div>
            )}
          </section>
        </>
      )}

      {connectOpen && dokployStatus?.localUrl && (
        <OneClickConnectDialog
          localUrl={dokployStatus.localUrl}
          deviceId={deviceId}
          onClose={() => setConnectOpen(false)}
          onConnected={connection => {
            setSnapshot(
              current =>
                current && {
                  ...current,
                  connections: [
                    ...current.connections.filter(value => value.id !== connection.id),
                    connection,
                  ],
                },
            );
            setDokployStatus(current =>
              current
                ? { ...current, connected: true, connectedConnectionId: connection.id }
                : current,
            );
            setConnectOpen(false);
            setSaved(true);
            void refreshStatus();
          }}
        />
      )}

      {createOpen && configuredConnections.length > 0 && (
        <CreateEnvironmentDialog
          connections={configuredConnections}
          workspaces={workspaces}
          deviceId={deviceId}
          onClose={() => setCreateOpen(false)}
          onConnectionUpdated={updated =>
            setSnapshot(
              current =>
                current && {
                  ...current,
                  connections: current.connections.map(value =>
                    value.id === updated.id ? updated : value,
                  ),
                },
            )
          }
          onSubmit={handleCreate}
        />
      )}

      {editing && (
        <ConnectionEditor
          connection={editing === 'new' ? null : editing}
          deviceId={deviceId}
          onClose={() => setEditing(null)}
          onSaved={next => {
            setSnapshot(
              current =>
                current && {
                  ...current,
                  connections: [
                    ...current.connections.filter(value => value.id !== next.id),
                    next,
                  ],
                },
            );
            setEditing(null);
            setSaved(true);
            void refreshStatus();
          }}
        />
      )}

      {designating && deviceId && (
        <DesignateProvisionerDialog
          deviceId={deviceId}
          connection={designating}
          orgs={adminOrgs}
          onClose={changed => {
            setDesignating(null);
            if (changed) {
              setSaved(true);
              void refresh();
            }
          }}
        />
      )}
      {editBudget && budget && (
        <BudgetEditor
          budget={budget}
          deviceId={deviceId}
          onClose={() => setEditBudget(false)}
          onSaved={next => {
            setSnapshot(current => current && { ...current, budget: next });
            setEditBudget(false);
            setSaved(true);
          }}
        />
      )}

      <EnvironmentConfirmation
        open={pullConfirm}
        title={tr('environments.advanced.pullTitle')}
        description={tr('environments.advanced.pullBody', {
          value1: dokployStatus?.defaultImage ?? '',
        })}
        confirmLabel={tr('environments.advanced.pullImage')}
        tone="primary"
        busy={pullBusy}
        busyLabel={tr('environments.advanced.pulling')}
        error={pullError}
        onCancel={() => {
          if (!pullBusy) {
            setPullConfirm(false);
            setPullError(null);
          }
        }}
        onConfirm={() => void handlePullImage()}
      />
    </div>
  );
}

function ConnectionRow({
  connection,
  deviceId,
  onEdit,
  sandboxOrgs,
  onDesignate,
}: {
  connection: EnvironmentConnectionDto;
  deviceId: string | null;
  onEdit(): void;
  sandboxOrgs: OrgSummary[];
  onDesignate(): void;
}) {
  const [busy, setBusy] = useState(false);
  const [success, setSuccess] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const test = async () => {
    if (busy) return;
    setBusy(true);
    setSuccess(false);
    setError(null);
    try {
      const result = await testEnvironmentConnection(connection.id, deviceId);
      if (result.ok) setSuccess(true);
      else setError(t('testFailed'));
    } catch (cause) {
      setError(environmentError(cause, 'testFailed'));
    } finally {
      setBusy(false);
    }
  };
  const egress = connection.allowedEgressHosts?.length ?? 0;
  return (
    <article className="env-item" aria-label={connection.name}>
      <div className="env-item-head">
        <span className="env-row-main">
          <span className="env-row-title">{connection.name}</span>
          <span className="env-row-meta">
            <span>{connection.baseUrl}</span>
            <code>{connection.image}</code>
            <span>{t('rootsCount', { n: formatNumber(connection.allowedRoots.length) })}</span>
            <span>{egress ? t('egressCount', { n: formatNumber(egress) }) : t('noEgress')}</span>
          </span>
        </span>
        <Tag tone={connection.configured ? 'success' : 'warning'}>
          {t(connection.configured ? 'configured' : 'unconfigured')}
        </Tag>
        {connection.purposes?.includes('sandboxes') ? <Tag tone="accent">{translate('sandboxes.purposeTag')}</Tag> : null}
        <div className="env-lifecycle">
          {success && (
            <span role="status" className="env-ok">
              {t('tested')}
            </span>
          )}
          {error && <ErrorMark message={error} onRetry={() => void test()} />}
          <button
            type="button"
            className="env-button"
            onClick={() => void test()}
            disabled={busy || !connection.configured}
          >
            {t(busy ? 'testing' : 'test')}
          </button>
          {!connection.configured && <ErrorMark kind="unavailable" message={t('unconfigured')} />}
          <button type="button" className="env-button" onClick={onEdit} disabled={busy}>
            {t('edit')}
          </button>
          {/* Only for an admin of an org, on their own relay device (docs/sandboxes.md). */}
          {deviceId && sandboxOrgs.length && connection.configured ? (
            <button type="button" className="env-button" onClick={onDesignate} disabled={busy}>
              {sandboxOrgs.length === 1
                ? translate('sandboxes.useForOrg', { org: sandboxOrgs[0]!.name })
                : translate('sandboxes.useForSandboxes')}
            </button>
          ) : null}
        </div>
      </div>
    </article>
  );
}
