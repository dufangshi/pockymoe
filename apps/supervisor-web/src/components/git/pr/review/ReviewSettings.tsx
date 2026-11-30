import { useEffect, useRef, useState } from 'react';
import { Select } from '@pockymoe/thread-ui';
import { formatNumber, useI18n } from '@pockymoe/thread-ui/i18n';
import type { WorkspaceDto } from '@pockymoe/shared';
import { request } from '../../../../lib/api';
import { rt } from './reviewText';

const GUIDE_MAX_CHARS = 4000;

export interface ReviewSettingsValue {
  removeAgentCredits: boolean;
  guideInstructions: string;
  guideWorkspaceInstructions: Record<string, string>;
  guideSource: 'auto' | 'codex' | 'claude' | 'upstream';
  guideModel: string;
}

/** Settings → Source control → Pull request review: the merge default and the
    review guide's writer and instructions (a workspace can override them). */
export function ReviewSettings({ apiRoot, value, busy, save }: { apiRoot: string; value: ReviewSettingsValue | undefined; busy: boolean; save(input: Record<string, unknown>): Promise<void> }) {
  useI18n();
  const current: ReviewSettingsValue = value ?? { removeAgentCredits: false, guideInstructions: '', guideWorkspaceInstructions: {}, guideSource: 'auto', guideModel: '' };
  const [workspaces, setWorkspaces] = useState<WorkspaceDto[]>([]);
  const [scope, setScope] = useState('');
  const stored = scope ? current.guideWorkspaceInstructions[scope] ?? '' : current.guideInstructions;
  const [text, setText] = useState(stored);
  const [model, setModel] = useState(current.guideModel);
  const textDirtyRef = useRef(false);
  const modelDirtyRef = useRef(false);
  useEffect(() => {
    if (!textDirtyRef.current) setText(stored);
  }, [stored]);
  useEffect(() => {
    if (!modelDirtyRef.current) setModel(current.guideModel);
  }, [current.guideModel]);
  useEffect(() => { void request<WorkspaceDto[]>(`${apiRoot}/workspaces`).then(setWorkspaces).catch(() => {}); }, [apiRoot]);
  const review = (patch: Partial<ReviewSettingsValue>) => save({ review: patch });

  return (
    <section className="pr-review-settings settings-section" aria-label={rt('settingsTitle')}>
      <div className="settings-section-head">
        <h4 className="settings-section-title">{rt('settingsTitle')}</h4>
        <p className="settings-note settings-section-desc">{rt('settingsDesc')}</p>
      </div>

      <div className="settings-card settings-card-rows">
        <label className="settings-row is-toggle">
          <span className="settings-row-copy">
            <span className="settings-row-label">{rt('removeCreditsDefault')}</span>
            <span className="settings-note settings-row-desc">{rt('removeCreditsHint')}</span>
          </span>
          <input
            type="checkbox"
            data-switch=""
            checked={current.removeAgentCredits}
            disabled={busy}
            onChange={event => { void review({ removeAgentCredits: event.target.checked }); }}
          />
        </label>
      </div>

      <div className="settings-row">
        <div className="settings-row-copy">
          <span className="settings-row-label">{rt('guideSource')}</span>
          <p className="settings-note settings-row-desc">{rt('guideSourceDesc')}</p>
        </div>
        <div className="settings-row-control">
          <Select
            aria-label={rt('guideSource')}
            value={current.guideSource}
            onValueChange={source => { void review({ guideSource: source as ReviewSettingsValue['guideSource'] }); }}
            options={[
              { value: 'auto', label: rt('sourceAuto') },
              { value: 'codex', label: 'Codex' },
              { value: 'claude', label: 'Claude Code' },
              { value: 'upstream', label: rt('sourceUpstream') },
            ]}
          />
        </div>
      </div>

      <form
        className="settings-card"
        onSubmit={event => {
          event.preventDefault();
          void review({ guideModel: model.trim() }).then(() => { modelDirtyRef.current = false; });
        }}
      >
        <div className="settings-card-body">
          <label className="settings-form-field">
            <span className="settings-form-label">{rt('guideModel')}</span>
            <input
              className="relay-input rounded-md"
              value={model}
              spellCheck={false}
              autoCapitalize="off"
              onChange={event => {
                modelDirtyRef.current = true;
                setModel(event.target.value);
              }}
            />
            <span className="settings-hint text-xs text-[var(--theme-fg-muted)]">{rt('guideModelDesc')}</span>
          </label>
        </div>
        <div className="settings-form-footer">
          <button type="submit" className="relay-button-primary min-h-9 rounded-md px-4" disabled={busy || model.trim() === current.guideModel}>
            {rt('save')}
          </button>
        </div>
      </form>

      <form
        className="settings-card"
        onSubmit={event => {
          event.preventDefault();
          void (scope
            ? review({ guideWorkspaceInstructions: { ...current.guideWorkspaceInstructions, [scope]: text } })
            : review({ guideInstructions: text })
          ).then(() => { textDirtyRef.current = false; });
        }}
      >
        <div className="settings-card-body">
          {workspaces.length > 0 && (
            <label className="settings-form-field">
              <span className="settings-form-label">{rt('guideWorkspace')}</span>
              <Select
                value={scope}
                onValueChange={next => {
                  textDirtyRef.current = false;
                  setScope(next);
                  setText(next ? current.guideWorkspaceInstructions[next] ?? '' : current.guideInstructions);
                }}
                options={[{ value: '', label: rt('all') }, ...workspaces.map(workspace => ({ value: workspace.id, label: workspace.label }))]}
              />
            </label>
          )}
          <label className="settings-form-field">
            <span className="settings-form-label">{rt('guideInstructions')}</span>
            <textarea
              className="pr-long-textarea"
              rows={4}
              maxLength={GUIDE_MAX_CHARS}
              value={text}
              onChange={event => {
                textDirtyRef.current = true;
                setText(event.target.value);
              }}
            />
            <span className="settings-char-hint">
              <span>{rt('guideInstructionsHint')}</span>
              <span>{formatNumber(text.length)} / {formatNumber(GUIDE_MAX_CHARS)}</span>
            </span>
          </label>
        </div>
        <div className="settings-form-footer">
          <button type="submit" className="relay-button-primary min-h-9 rounded-md px-4" disabled={busy || text === stored}>
            {rt('save')}
          </button>
        </div>
      </form>
    </section>
  );
}
