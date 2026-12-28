import { useHandoffModelNames } from '../pages/useHandoffModelNames';
import { TurnNotification } from './TurnNotification';
import { useCallback, useMemo } from 'react';
import { GraphChatThreadChatPanel, ThreadLoadingIndicator, type QuoteScope, createWorkspacePathResolver, localFileHref, permissionModeOf, promptHistoryFromTurns, relativeWorkspacePath, type ThreadComposerProps, type ThreadContextInspector } from '@pockymoe/thread-ui';
import { composerAgentLabel } from '../pages/threadAgentLabel';
import { translate as t, useI18n } from '@pockymoe/thread-ui/i18n';
import {
  buildLinkedFileUrl,
  buildThreadImageAssetUrl,
  buildWorkspaceRawFileUrl,
  canReadLinkedFiles,
  fetchThreadHistoryItemDetail,
  fetchThreadTurnDetail,
  fetchWorkspaceFileTree,
  fetchLinkedFile,
  fetchThreadContext, fetchThreadContextSteps, fetchThreadTurnOutline,
  relayModeActive,
} from '../lib/api';
import { filesConfinedToWorkspace } from '../lib/shareRules';
import type { useWorkbenchReference } from '../pages/useWorkbenchReference';
import { resolveThreadContextUsage } from '../pages/threadDetailModel';
import { useThreadFileSearch } from '../pages/useThreadFileSearch';

export function WorkbenchReferencePane({
  controller,
  onOpenThread,
  draft, onDraftChange, sendShortcut, onOpenWorkspaceFile, onOpenHarness, modelPicker, onQuoteScope, note,
}: {
  controller: ReturnType<typeof useWorkbenchReference>;
  onOpenThread: (id: string) => void;
  draft: { prompt: string; attachments: NonNullable<ThreadComposerProps['draftAttachments']> };
  onDraftChange: ThreadComposerProps['onDraftChange'];
  sendShortcut: ThreadComposerProps['sendShortcut'];
  onOpenHarness?: (composerFocusOwner?: string) => void;
  /** The pane's own model picker source: facts and, for its owner, switching agents. */
  modelPicker?: ThreadComposerProps['modelPicker'];
  onOpenWorkspaceFile?: (input: {path: string; line?: number}) => void;
  /** The pane's quoting, once its composer is ready (a side chat's first quote). */
  onQuoteScope?: (scope: QuoteScope | null) => void;
  /** One quiet line above the conversation, e.g. how a side chat knows its thread. */
  note?: string | null;
}) {
  useI18n();
  const { detail, error, loadEarlier, loadingEarlier, retry } = controller;
  const threadId = detail?.thread.id;
  const describeHandoffModel = useHandoffModelNames(detail?.turns, controller.deviceId, detail?.harnessSwitches);
  // The pane's own device, and no settings link: it may be another device than the page's.
  const contextInspector = useMemo<ThreadContextInspector | null>(() => threadId && controller.canControl ? {
    load: options => fetchThreadContext(threadId, options, controller.deviceId),
    loadSteps: () => fetchThreadContextSteps(threadId, controller.deviceId),
  } : null, [threadId, controller.canControl, controller.deviceId]);
  const loadTurnOutline = useCallback(() => fetchThreadTurnOutline(threadId!, controller.deviceId), [threadId, controller.deviceId]);
  const relayReference = controller.deviceId !== 'local' && relayModeActive();
  const referenceWorkspaceAccess = !relayReference || controller.access?.kind === 'owner'
    ? 'write'
    : controller.access?.kind === 'shared' &&
        ((controller.access.scope === 'device' && controller.access.workspaceScope !== 'selected') ||
          controller.access.workspaceId === detail?.workspace.id)
      ? controller.access.workspaceAccess
      : 'none';
  const referenceAllowsLinkedFiles =
    !relayReference || controller.access?.kind === 'owner' || canReadLinkedFiles(controller.access);
  const referenceConfined = filesConfinedToWorkspace(controller.access, relayReference);
  const referenceAccessPending = relayReference && !controller.accessReady;
  const searchFiles = useThreadFileSearch({ threadId, deviceId: controller.deviceId, enabled: !referenceAccessPending && referenceWorkspaceAccess !== 'none' });
  const adapter = useMemo(
    () => ({
      getImageAssetUrl: ({
        threadId,
        path,
        variant,
      }: {
        threadId: string;
        path: string;
        variant?: 'thumbnail';
      }) => buildThreadImageAssetUrl(threadId, { path, variant }, controller.deviceId),
      resolveHref: (href: string) => {
        const path = localFileHref(href, typeof window === 'undefined' ? undefined : window.location.origin);
        if (!path) return href;
        if (!detail || referenceWorkspaceAccess === 'none') return '';
        const relative = relativeWorkspacePath(path, detail.workspace.absPath);
        if (relative === null) {
          if (!referenceAllowsLinkedFiles || referenceConfined) return '';
          return buildLinkedFileUrl(detail.thread.id, path, controller.deviceId);
        }
        return buildWorkspaceRawFileUrl(detail.workspace.id, { path: relative }, controller.deviceId, detail.thread.id);
      },
      ...(referenceAccessPending ? { resolveHrefPending: true } : {}),
      onLoadHistoryItemDetail: (itemId: string) =>
        fetchThreadHistoryItemDetail(threadId!, itemId, controller.deviceId),
      onLoadTurnDetail: (turnId: string) =>
        fetchThreadTurnDetail(threadId!, turnId, controller.deviceId),
      onOpenLinkedThread: onOpenThread,
      ...(onOpenWorkspaceFile ? {onOpenWorkspaceFile} : {}),
      workspaceRootPath: detail?.workspace.absPath,
      ...(detail ? { resolveWorkspacePath: createWorkspacePathResolver({
        listTree: input => fetchWorkspaceFileTree(detail.workspace.id, { path: input.path ?? null }, controller.deviceId),
        ...(controller.deviceId === 'local' || canReadLinkedFiles(controller.access) ? { statLinkedFile: (input: {threadId: string; path: string}) => fetchLinkedFile(input.threadId, input.path, controller.deviceId) } : {}),
      }, { threadId: detail.thread.id, workspaceId: detail.workspace.id }, detail.workspace.absPath) } : {}),
    }),
    [threadId, onOpenThread, controller.deviceId, onOpenWorkspaceFile, detail, controller.access, referenceWorkspaceAccess, referenceAllowsLinkedFiles, referenceConfined, referenceAccessPending],
  );
  return (
    <>
      {error && (
        <div className="workbench-reference-status" role="status">
          {!detail && <p>{t('workbench.referenceUnavailable')}</p>}
          <p>{error}</p>
          <button onClick={retry}>{t('workbench.retryReference')}</button>
        </div>
      )}
      {detail ? (
        <>
          <GraphChatThreadChatPanel
            key={`${controller.deviceId}:${detail.thread.id}`}
            detail={detail}
            floatingDesktopComposer
            {...(note ? { beforeTimelineContent: <p className="workbench-reference-note" role="note">{note}</p> } : {})}
            adapter={{
              ...(onQuoteScope ? { onQuoteScope } : {}),
              openThread: onOpenThread,
              loadTurnOutline,
              loadTurnPage: controller.loadTurnPage,
              sendPrompt: controller.send,
              ...(controller.canControl ? {
                cancelPendingSteer: async (_threadId, queueId) => { await controller.cancelQueued(queueId); },
                resumePendingPrompt: async (_threadId: string, queueId: string) => { await controller.resumeQueued(queueId); },
                setUsageLimitResume: async (_threadId: string, resume: boolean) => { await controller.setLimitResume(resume); },
                ...(controller.capabilities?.turns.steer ? { steerPendingPrompt: async (_threadId: string, queueId: string) => { await controller.steerQueued(queueId); } } : {}),
              } : {}),
            }}
            timelineAdapter={adapter}
            transcriptItemCount={detail.turns.reduce((total, turn) => total + turn.items.length, 0)}
            timelineProps={{
              stateKey: `${controller.deviceId}:${detail.thread.id}`,
              describeHandoffModel,
              renderTurnNotification: turnId => <TurnNotification key={`${controller.deviceId}:${threadId}:${turnId}`} deviceId={controller.deviceId === 'local' ? null : controller.deviceId} threadId={threadId!} turnId={turnId} />,
              liveItems: detail.liveItems ?? null,
              respondingRequestId: controller.respondingRequestId,
              ...(controller.canControl ? { onRespondToRequest: controller.respond } : {}),
              activityNotes: detail.activityNotes ?? [],
              onLoadEarlier: loadEarlier,
              loadingEarlier,
            }}
            composerProps={{
              sendShortcut: sendShortcut ?? 'ctrlEnter',
              busy: controller.busy,
              settingsBusy: controller.busy,
              uploadProgress: controller.uploadProgress,
              onCancelUpload: controller.cancelUpload,
              error: null,
              shellAvailable: false,
              model: detail.thread.model,
              agentLabel: composerAgentLabel(detail.thread) ?? detail.thread.provider,
              reasoningEffort: detail.thread.reasoningEffort,
              collaborationMode: detail.thread.collaborationMode,
              permissionMode: permissionModeOf(detail.thread),
              fastMode: detail.thread.fastMode ?? false,
              modelOptions: controller.models,
              contextUsage: resolveThreadContextUsage(detail),
              contextInspector,
              capabilities: controller.capabilities ? {
                ...controller.capabilities,
                turns: { ...controller.capabilities.turns, compact: false },
                branching: { ...controller.capabilities.branching, fork: false, resumeAt: false, forkAt: false },
                controls: { ...controller.capabilities.controls, goals: false },
                management: { ...controller.capabilities.management, skills: false, mcpStatus: false, hooks: false, hostConfigFiles: false },
              } : null,
              negotiatedImageCapable: controller.negotiatedImageCapable,
              threadConnected: detail.thread.isLoaded,
              disabled: Boolean(controller.disabledReason),
              disabledPlaceholder: controller.disabledReason ?? undefined,
              draftPrompt: draft.prompt,
              draftAttachments: draft.attachments,
              onDraftChange,
              onSearchFiles: searchFiles,
              // A guest's own prompts need their account, which this pane does not know.
              promptHistory: () => !relayReference || controller.access?.kind === 'owner' ? promptHistoryFromTurns(detail.turns) : [],
              livePlan: detail.livePlan && detail.livePlan.turnId === detail.thread.activeTurnId ? detail.livePlan : null,
              canInterrupt: Boolean(controller.canControl && detail.thread.activeTurnId),
              ...(controller.canControl ? {
                ...(onOpenHarness ? { onOpenHarness } : {}),
                ...(modelPicker ? { modelPicker } : {}),
                onInterrupt: async () => { await controller.interrupt(); },
                onUpdateSettings: async input => { await controller.updateSettings(input); },
              } : {}),
            }}
          />
        </>
      ) : (
        !error && (
          <ThreadLoadingIndicator />
        )
      )}
    </>
  );
}
