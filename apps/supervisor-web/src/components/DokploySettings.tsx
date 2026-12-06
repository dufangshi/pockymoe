import { useCallback, useEffect, useState } from 'react';
import { ChevronRight, Download, Plus, RefreshCw } from 'lucide-react';
import { ErrorMark } from '@pockymoe/thread-ui';
import { formatNumber, translate, useI18n } from '@pockymoe/thread-ui/i18n';
import { fetchRelayPortal, relayModeActive } from '../lib/api';
import { createSandboxForMe, offerApi, offerSandbox, withdrawOnHost, type SandboxOffer } from '../lib/sandboxFriend';
import { useReverification } from './sandboxes/parts';
import type { OrgSummary } from '../lib/orgApi';
import { DesignateProvisionerDialog, useAdminOrgs } from './sandboxes/SandboxDialogs';
import { useSettingsDevice } from '../lib/settingsDevice';
import {
  createStandaloneSandbox,
  pullDokployImage,
  servesSandboxes,
  testEnvironmentConnection,
  type CreateStandaloneSandboxInput,
  type EnvironmentConnectionDto,
  type SandboxResourceDto,
} from '../lib/environmentApi';
import { environmentText as t } from '../lib/environmentI18n';
import { ConnectionEditor } from './environments/ConnectionEditor';
import { BudgetEditor } from './environments/BudgetEditor';
import { EnvironmentCard } from './environments/EnvironmentCard';
import { EnvironmentConfirmation } from './environments/EnvironmentConfirmation';
import { CreateSandboxDialog, type SandboxJoin } from './environments/CreateSandboxDialog';
import { DokployStatusCard, useDokployStatus } from './environments/DokployStatusCard';
import { OneClickConnectDialog } from './environments/OneClickConnectDialog';
import { environmentError, gibValue, useEnvironmentSnapshot } from './environments/model';
import { SectionHeading, Tag } from './environments/ui';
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

/** Standalone sandboxes first, then the org sandboxes this device provisions;
 *  newest change first within each. Deleted records are not listed. */
const bySandboxKind = (a: SandboxResourceDto, b: SandboxResourceDto) =>
  Number(a.kind === 'org') - Number(b.kind === 'org') ||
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

  const sandboxes = snapshot?.sandboxes.filter(sandbox => sandbox.state !== 'deleted').sort(bySandboxKind) ?? [];
  // An org admin's own relay device can provision that org's sandboxes (docs/sandboxes.md#web).
  const adminOrgs = useAdminOrgs(!!deviceId && relayModeActive());
  const [designating, setDesignating] = useState<EnvironmentConnectionDto | null>(null);
  const allConnections = snapshot?.connections ?? [];
  const configuredConnections = allConnections.filter(c => c.configured && servesSandboxes(c));
  const running = sandboxes.filter(sandbox => sandbox.state === 'running' || sandbox.state === 'starting').length;
  const budget = snapshot?.budget;
  const jobRunning = dokployStatus?.job?.state === 'running';

  const replaceSandbox = (next: SandboxResourceDto) =>
    setSnapshot(current =>
      current && {
        ...current,
        sandboxes: [next, ...current.sandboxes.filter(sandbox => sandbox.id !== next.id)],
      },
    );

  // Joining an account needs Relay and a device of this account to run it on.
  const canJoin = !!deviceId && relayModeActive();
  const reverification = useReverification();
  const [hostName, setHostName] = useState('');
  const [offers, setOffers] = useState<SandboxOffer[]>([]);
  const loadOffers = useCallback(async () => {
    if (!canJoin || !deviceId) return;
    const listed = await offerApi.list(deviceId).catch(() => null);
    if (listed) setOffers(listed.offers);
  }, [canJoin, deviceId]);
  useEffect(() => {
    if (!canJoin || !deviceId) return;
    void loadOffers();
    void fetchRelayPortal().then(portal => setHostName(portal.devices?.find(d => d.id === deviceId)?.name ?? ''), () => {});
  }, [canJoin, deviceId, loadOffers]);
  // The friend declined (or the offer was withdrawn elsewhere): the host stops
  // waiting, so the sandbox can run here, local only.
  useEffect(() => {
    if (!deviceId) return;
    for (const sandbox of snapshot?.sandboxes ?? []) {
      const offer = offers.find(o => o.sandboxId === sandbox.id && o.friendUserId === sandbox.friend?.userId);
      if (sandbox.friend?.state !== 'waiting' || !offer || (offer.status !== 'declined' && offer.status !== 'cancelled')) continue;
      void withdrawOnHost(deviceId, sandbox.id).then(
        ({ friend }) => replaceSandbox({ ...sandbox, friend }),
        () => {},
      );
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [offers, snapshot?.sandboxes, deviceId]);

  const handleCreate = async (input: CreateStandaloneSandboxInput, join: SandboxJoin) => {
    if (join.mode !== 'none' && deviceId) {
      replaceSandbox(join.mode === 'mine'
        ? await createSandboxForMe(deviceId, input, reverification.run)
        : await offerSandbox(deviceId, input, join.account));
      if (join.mode === 'friend') void loadOffers();
    } else {
      replaceSandbox(await createStandaloneSandbox(input, deviceId));
    }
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

      {snapshot && budget && (
        <>
          <section className="env-section" aria-label={tr('environments.sandbox.heading')}>
            <SectionHeading title={tr('environments.sandbox.heading')} count={sandboxes.length}>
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
                {tr('environments.sandbox.newAction')}
              </button>
            </SectionHeading>
            {!sandboxes.length ? (
              <p className="env-empty">{tr('environments.sandbox.empty')}</p>
            ) : (
              <div className="env-group env-list">
                {sandboxes.map(sandbox => (
                  <EnvironmentCard
                    key={sandbox.id}
                    sandbox={sandbox}
                    deviceId={deviceId}
                    connection={snapshot.connections.find(c => c.id === sandbox.connectionId)}
                    offer={offers.find(o => o.sandboxId === sandbox.id && o.friendUserId === sandbox.friend?.userId) ?? null}
                    onUpdate={next => { replaceSandbox(next); if (next.friend) void loadOffers(); }}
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
                        <small>{t('budgetMax')}</small>
                      </dd>
                    </div>
                    <div>
                      <dt>{t('memoryShort')}</dt>
                      <dd>
                        <b>{t('gibUnit', { n: formatNumber(gibValue(budget.maxMemoryBytes)) })}</b>
                        <small>{t('budgetMax')}</small>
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
        <CreateSandboxDialog
          connections={configuredConnections}
          deviceId={deviceId}
          accountJoin={canJoin ? { hostName } : null}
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
      {reverification.window}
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
  return (
    <article className="env-item" aria-label={connection.name}>
      <div className="env-item-head">
        <span className="env-row-main">
          <span className="env-row-title">{connection.name}</span>
          <span className="env-row-meta">
            <span>{connection.baseUrl}</span>
            <code>{connection.image}</code>
            <span>{t('rootsCount', { n: formatNumber(connection.allowedRoots.length) })}</span>
          </span>
        </span>
        <Tag tone={connection.configured ? 'success' : 'warning'}>
          {t(connection.configured ? 'configured' : 'unconfigured')}
        </Tag>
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
