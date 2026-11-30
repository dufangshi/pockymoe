import { useEffect, useRef, useState } from 'react';
import { ErrorMark, PathChip } from '@pockymoe/thread-ui';
import { translate, useI18n } from '@pockymoe/thread-ui/i18n';
import type { WorkspaceSettingsDto } from '../../../../packages/shared/src/index';
import { ApiError, fetchWorkspaceSettings, updateWorkspaceSettings } from '../lib/api';
import { useDeviceResource } from '../lib/useDeviceResource';
import { SettingsSkeleton } from './SettingsSkeleton';

/**
 * Where new projects go on one device. `deviceId` names the device every read
 * and save goes to (null: this Supervisor); the owner keys this panel by device,
 * so one device's values and draft are never shown or saved as another's.
 */
export function WorkspaceDefaultsSettings({ deviceId }: { deviceId: string | null }) {
  useI18n();
  const resource = useDeviceResource<WorkspaceSettingsDto>(
    deviceId,
    'config/workspace-settings',
    () => fetchWorkspaceSettings(deviceId),
  );
  const workspaceSettings = resource.data ?? null;
  const [devHomeDraft, setDevHomeDraft] = useState(() => workspaceSettings?.devHome ?? '');
  const dirtyRef = useRef(false);
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);

  // Sync fresh server values into pristine forms only; unsaved edits stay intact.
  useEffect(() => {
    if (!workspaceSettings) return;
    if (!dirtyRef.current) setDevHomeDraft(workspaceSettings.devHome);
  }, [workspaceSettings]);

  const loadError = resource.error
    ? (resource.error instanceof ApiError
      ? resource.error.message
      : translate("files.unableToLoadWorkspaceSettings"))
    : null;

  async function handleSaveWorkspaceSettings() {
    const devHome = devHomeDraft.trim();
    if (!devHome || saving) {
      return;
    }

    setSaving(true);
    setMessage(null);
    setSaveError(null);

    try {
      const updated = await updateWorkspaceSettings({
        devHome,
      }, deviceId);
      dirtyRef.current = false;
      resource.set(updated);
      setDevHomeDraft(updated.devHome);
      setMessage(translate("files.workspaceDefaultsSaved"));
    } catch (error) {
      setSaveError(
        error instanceof ApiError
          ? error.message
          : translate("files.unableToSaveWorkspaceSettings"),
      );
    } finally {
      setSaving(false);
    }
  }

  return (
    <section className="settings-section">
      <div className="settings-section-head">
        <h3 className="settings-section-title">
          {translate("files.workspaceDefaults")}</h3>
        <p className="settings-hint settings-section-desc">
          {translate("files.gitProjectsCloneIntoDevHomeNew")}</p>
      </div>
      {resource.loading && !workspaceSettings ? (
        <SettingsSkeleton rows={2} />
      ) : (
        /* One column that never grows past the panel: long paths shorten. */
        <div className="settings-card">
          <div className="settings-card-body">
            <div className="settings-row">
              <div className="settings-row-copy">
                <span className="settings-row-label">{translate("files.workspaceRoot")}</span>
                <div className="flex min-w-0 items-center gap-1 text-xs leading-5 text-[var(--theme-fg-soft)]">
                  {workspaceSettings?.workspaceRoot
                    ? <PathChip path={workspaceSettings.workspaceRoot} />
                    : translate("files.unavailable")}
                  {/* Nothing was read: the reason and a Retry on the mark. */}
                  {!workspaceSettings && loadError ? (
                    <ErrorMark message={loadError} onRetry={() => void resource.reload()} />
                  ) : null}
                </div>
              </div>
            </div>
            <label htmlFor="settings-dev-home" className="settings-form-field">
              <span className="settings-form-label">{translate("files.devHome")}</span>
              <input
                disabled={saving}
                id="settings-dev-home"
                value={devHomeDraft}
                onChange={(event) => {
                  dirtyRef.current = true;
                  setDevHomeDraft(event.target.value);
                  setMessage(null);
                  setSaveError(null);
                }}
                // A preference: leaving the field or pressing Enter saves it.
                onBlur={() => {
                  const draft = devHomeDraft.trim();
                  if (draft && workspaceSettings && draft !== workspaceSettings.devHome) void handleSaveWorkspaceSettings();
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                    event.preventDefault();
                    void handleSaveWorkspaceSettings();
                  }
                }}
                placeholder="/Users/name/dev"
                className="relay-input min-h-10 w-full min-w-0 rounded-md disabled:cursor-wait disabled:opacity-60"
              />
            </label>
          </div>
          <div className="settings-form-footer">
            {message ? (
              <span className="settings-form-footer-note is-success" role="status">
                {message}
              </span>
            ) : null}
            {workspaceSettings && saveError ? (
              <ErrorMark message={saveError} onRetry={() => void handleSaveWorkspaceSettings()} />
            ) : null}
            <button
              type="button"
              aria-label={translate("files.saveWorkspaceDefaults")}
              onClick={() => void handleSaveWorkspaceSettings()}
              disabled={saving || !devHomeDraft.trim() || (workspaceSettings !== null && devHomeDraft.trim() === workspaceSettings.devHome)}
              className="relay-button-primary min-h-9 shrink-0 rounded-md px-4"
            >
              {saving ? translate("files.saving") : translate("files.save")}
            </button>
          </div>
        </div>
      )}
    </section>
  );
}
