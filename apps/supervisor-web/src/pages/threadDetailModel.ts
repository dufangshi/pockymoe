import {
  mergeLatestThreadTurns,
  mergeThreadHistoryItem,
  prependEarlierThreadTurns,
  type ModelOptionDto,
  type ThreadDetailDto,
  type ThreadDto,
  type ThreadEventEnvelope,
  type ThreadHistoryItemDto,
  type ThreadLivePlanDto,
  type ThreadTurnPriceEstimateDto,
  type ThreadTurnTokenUsageDto,
} from '@pockymoe/shared';
import { ApiError } from '../lib/api';

export function prependTurns(
  existing: ThreadDetailDto['turns'],
  older: ThreadDetailDto['turns'],
) {
  return prependEarlierThreadTurns(existing, older);
}

export function appendLatestTurns(
  existing: ThreadDetailDto['turns'],
  latest: ThreadDetailDto['turns'],
  activeTurnId: string | null = null,
) {
  const existingById = new Map(existing.map((turn) => [turn.id, turn]));
  const withLiveUsage = latest.map((turn) => {
    const previous = existingById.get(turn.id);
    // A detail request may have started before the latest usage event arrived.
    // Keep the newer running total, but always accept an authoritative final turn.
    if (
      turn.status === 'inProgress' &&
      previous?.status === 'inProgress' &&
      previous.tokenUsage &&
      previous.tokenUsage.total.totalTokens > (turn.tokenUsage?.total.totalTokens ?? -1)
    ) {
      return {
        ...turn,
        model: previous.model ?? turn.model ?? null,
        reasoningEffort: previous.reasoningEffort ?? turn.reasoningEffort ?? null,
        reasoningEffortAvailable: previous.reasoningEffortAvailable ?? turn.reasoningEffortAvailable ?? null,
        tokenUsage: previous.tokenUsage,
        priceEstimate: previous.priceEstimate ?? null,
      };
    }
    return turn;
  });
  return mergeLatestThreadTurns(existing, withLiveUsage, activeTurnId);
}

export function applyLiveItemTimestampsToTurns(
  turns: ThreadDetailDto['turns'],
  liveItems: NonNullable<ThreadDetailDto['liveItems']> | null,
) {
  if (!liveItems || liveItems.items.length === 0) {
    return turns;
  }

  return turns.map((turn) => {
    if (turn.id !== liveItems.turnId) {
      return turn;
    }

    const timestampedLiveItems = liveItems.items.filter(
      (item) => item.createdAt,
    );
    if (timestampedLiveItems.length === 0) {
      return turn;
    }

    const liveItemsById = new Map(
      timestampedLiveItems.map((item) => [item.id, item]),
    );
    const usedLiveAgentIds = new Set<string>();
    let changed = false;
    const nextItems = turn.items.map((item) => {
      if (item.createdAt && item.createdAt !== turn.startedAt) {
        return item;
      }

      let liveItem = liveItemsById.get(item.id);
      if (!liveItem && item.kind === 'agentMessage') {
        liveItem = timestampedLiveItems.find(
          (candidate) =>
            candidate.kind === 'agentMessage' &&
            !usedLiveAgentIds.has(candidate.id) &&
            candidate.text.trim().length >= 8 &&
            item.text.trim().includes(candidate.text.trim()),
        );
      }

      if (!liveItem?.createdAt || liveItem.createdAt === turn.startedAt) {
        return item;
      }

      usedLiveAgentIds.add(liveItem.id);
      changed = true;
      return { ...item, createdAt: liveItem.createdAt };
    });

    return changed ? { ...turn, items: nextItems } : turn;
  });
}

export function mergePendingRequestIntoDetail(
  detail: ThreadDetailDto,
  request: ThreadDetailDto['pendingRequests'][number],
): ThreadDetailDto {
  return {
    ...detail,
    pendingRequests: [
      ...detail.pendingRequests.filter((entry) => entry.id !== request.id),
      request,
    ],
  };
}

export function removePendingRequestFromDetail(
  detail: ThreadDetailDto,
  requestId: string,
): ThreadDetailDto {
  const pendingRequests = detail.pendingRequests.filter(
    (entry) => entry.id !== requestId,
  );
  return pendingRequests.length === detail.pendingRequests.length
    ? detail
    : {
        ...detail,
        pendingRequests,
      };
}

/**
 * The Supervisor's list of what it waits for, plus a request that arrived over
 * the socket after that list was asked for. Everything else it does not list is
 * settled, also when the event that said so was missed (a phone that slept):
 * its card would offer answers nobody is waiting for.
 */
export function mergePendingRequests(
  current: ThreadDetailDto['pendingRequests'],
  incoming: ThreadDetailDto['pendingRequests'],
  resolvedRequestIds: ReadonlySet<string>,
  { arrivals, askedAt }: {
    /** When each request's own event arrived. */
    arrivals?: ReadonlyMap<string, number>;
    /** When the incoming list was asked for; unknown keeps what is there. */
    askedAt?: number | undefined;
  } = {},
) {
  const listed = new Set(incoming.map((request) => request.id));
  return [
    ...incoming,
    ...current.filter((request) => !listed.has(request.id)
      && (askedAt === undefined || (arrivals?.get(request.id) ?? 0) >= askedAt)),
  ]
    .filter((request) => !resolvedRequestIds.has(request.id))
    .sort((left, right) => left.createdAt.localeCompare(right.createdAt));
}

/** Nothing waits for this answer any more: it was given elsewhere, or the turn
    ended. Devices before 0.14.54 answer 404 instead of 409. */
export function requestIsGone(error: unknown) {
  return error instanceof ApiError && (error.statusCode === 409
    || (error.statusCode === 404 && /request not found/i.test(error.payload.message)));
}

export function isThreadActionRequest(
  value: unknown,
): value is ThreadDetailDto['pendingRequests'][number] {
  if (!value || typeof value !== 'object') {
    return false;
  }
  const request = value as Partial<ThreadDetailDto['pendingRequests'][number]>;
  return (
    typeof request.id === 'string' &&
    (request.kind === 'requestUserInput' ||
      request.kind === 'permissionRequest' ||
      request.kind === 'planDecision') &&
    typeof request.title === 'string' &&
    typeof request.createdAt === 'string' &&
    Array.isArray(request.questions)
  );
}

export function mergeLiveHistoryItem(
  current: ThreadHistoryItemDto | undefined,
  incoming: ThreadHistoryItemDto,
): ThreadHistoryItemDto {
  if (!current || current.kind !== incoming.kind) {
    return incoming;
  }

  const mergeOrderingHints = (
    item: ThreadHistoryItemDto,
  ): ThreadHistoryItemDto => {
    let nextItem = item;
    const sequence =
      typeof incoming.sequence === 'number' &&
      Number.isFinite(incoming.sequence)
        ? incoming.sequence
        : typeof current.sequence === 'number' &&
            Number.isFinite(current.sequence)
          ? current.sequence
          : null;
    if (sequence !== null && nextItem.sequence !== sequence) {
      nextItem = { ...nextItem, sequence };
    }

    const transcriptOrder =
      typeof incoming.transcriptOrder === 'number' &&
      Number.isFinite(incoming.transcriptOrder)
        ? incoming.transcriptOrder
        : typeof current.transcriptOrder === 'number' &&
            Number.isFinite(current.transcriptOrder)
          ? current.transcriptOrder
          : null;
    if (
      transcriptOrder !== null &&
      nextItem.transcriptOrder !== transcriptOrder
    ) {
      nextItem = { ...nextItem, transcriptOrder };
    }

    return nextItem;
  };

  return mergeOrderingHints(mergeThreadHistoryItem(current, incoming));
}

export function reconcileLiveItemsWithDetail(
  current: NonNullable<ThreadDetailDto['liveItems']> | null,
  incoming: NonNullable<ThreadDetailDto['liveItems']> | null,
  turns: ThreadDetailDto['turns'],
): NonNullable<ThreadDetailDto['liveItems']> | null {
  if (!current) {
    return incoming;
  }

  if (incoming && incoming.turnId !== current.turnId) {
    return incoming;
  }

  const materializedTurn = turns.find((turn) => turn.id === current.turnId);
  const materializedItemsById = new Map(
    materializedTurn?.items.map((item) => [item.id, item]) ?? [],
  );
  const materializedAgentTexts =
    materializedTurn?.items
      .filter((item) => item.kind === 'agentMessage')
      .map((item) => item.text.trim())
      .filter(Boolean) ?? [];
  const isCoveredByMaterializedAgentText = (item: ThreadHistoryItemDto) =>
    item.kind === 'agentMessage' &&
    item.text.trim().length > 0 &&
    materializedAgentTexts.some((text) => text.includes(item.text.trim()));

  const isCoveredByMaterializedItem = (item: ThreadHistoryItemDto) => {
    const materialized = materializedItemsById.get(item.id);
    if (!materialized) {
      return isCoveredByMaterializedAgentText(item);
    }
    if (
      materialized.kind !== item.kind ||
      (typeof item.sequence === 'number' &&
        Number.isFinite(item.sequence) &&
        materialized.sequence !== item.sequence)
    ) {
      return false;
    }
    if (mergeThreadHistoryItem(item, materialized).status !== materialized.status) {
      return false;
    }
    // A response fetched before the latest delta can contain the same item ID
    // while still missing its newest text. Keep that live overlay until caught up.
    if (item.kind === 'agentMessage' || item.kind === 'reasoning') {
      return (
        materialized.text.includes(item.text.trim()) &&
        (!item.detailText?.trim() ||
          (materialized.detailText ?? materialized.text).includes(item.detailText.trim()))
      );
    }
    return true;
  };

  if (!incoming) {
    const remainingItems = current.items.filter(
      (item) => !isCoveredByMaterializedItem(item),
    );
    return remainingItems.length === 0
      ? null
      : {
          ...current,
          items: remainingItems,
        };
  }

  const currentItemsById = new Map(
    current.items.map((item) => [item.id, item]),
  );
  const incomingItemsById = new Map(
    incoming.items.map((item) => [item.id, item]),
  );
  const orderedIds = [
    ...current.items.map((item) => item.id),
    ...incoming.items
      .map((item) => item.id)
      .filter((id) => !currentItemsById.has(id)),
  ];
  const items = orderedIds
    .map((id) => {
      const incomingItem = incomingItemsById.get(id);
      const currentItem = currentItemsById.get(id);
      if (!incomingItem) {
        return currentItem && !isCoveredByMaterializedItem(currentItem)
          ? currentItem
          : null;
      }
      return mergeLiveHistoryItem(currentItem, incomingItem);
    })
    .filter((item): item is ThreadHistoryItemDto => Boolean(item));

  return items.length === 0
    ? null
    : {
        turnId: incoming.turnId,
        items,
        updatedAt:
          incoming.updatedAt.localeCompare(current.updatedAt) >= 0
            ? incoming.updatedAt
            : current.updatedAt,
      };
}

export function appendLiveAgentDeltaToItems(
  current: NonNullable<ThreadDetailDto['liveItems']> | null,
  turns: ThreadDetailDto['turns'],
  event: {
    turnId: string;
    itemId: string;
    delta: string;
    text?: string | null;
    sequence: number | null;
    createdAt?: string | null;
  },
): NonNullable<ThreadDetailDto['liveItems']> {
  const { turnId, itemId, delta, sequence, createdAt } = event;
  const currentItems = current?.turnId === turnId ? current.items : [];
  const currentItem = currentItems.find((item) => item.id === itemId);
  const persisted = turns.find((turn) => turn.id === turnId)?.items.find(
    (item) => item.id === itemId && item.kind === 'agentMessage',
  );
  const existing = persisted
    ? mergeLiveHistoryItem(currentItem, persisted)
    : currentItem;
  const updatedAt = new Date().toISOString();
  const text = typeof event.text === 'string'
    ? existing?.kind === 'agentMessage' && existing.text.length > event.text.length
      ? existing.text
      : event.text
    : `${existing?.kind === 'agentMessage' ? existing.text : ''}${delta}`;
  const nextItem: ThreadHistoryItemDto = existing?.kind === 'agentMessage'
    ? {
        ...existing,
        text,
        sequence: sequence ?? existing.sequence ?? null,
      }
    : {
        id: itemId,
        kind: 'agentMessage',
        text,
        sequence,
        createdAt: createdAt ?? updatedAt,
      };
  return {
    turnId,
    items: currentItem
      ? currentItems.map((item) => item.id === itemId ? nextItem : item)
      : [...currentItems, nextItem],
    updatedAt,
  };
}

export function mergeThreadIntoList(existing: ThreadDto[], thread: ThreadDto) {
  const remaining = existing.filter((entry) => entry.id !== thread.id);
  return [thread, ...remaining];
}

/**
 * A list with one conversation read again on its own (`/group`), when the whole
 * list could not be read. The answer names only `groupId` and its descendants,
 * as if `groupId` were a root: threads outside it stay listed, and an agent
 * thread stays in the conversation it is known to belong to.
 */
export function mergeThreadGroup(existing: ThreadDto[], group: ThreadDto[], groupId: string) {
  const known = new Map(existing.map((thread) => [thread.id, thread]));
  const read = new Set(group.map((thread) => thread.id));
  return [
    ...group.map((thread) => {
      const before = known.get(thread.id);
      return before?.rootThreadId && before.rootThreadId !== groupId
        ? { ...thread, parentThreadId: before.parentThreadId ?? null, rootThreadId: before.rootThreadId }
        : thread;
    }),
    ...existing.filter((thread) => !read.has(thread.id) && thread.id !== groupId && thread.rootThreadId !== groupId),
  ];
}

function parseTimestampMs(value: string | null | undefined): number {
  if (!value) return Number.NaN;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : Number.NaN;
}

function isTerminalStatus(status: ThreadDetailDto['turns'][number]['status'] | undefined) {
  return status === 'completed' || status === 'failed' || status === 'interrupted';
}

export function applyTurnSettlement(
  detail: ThreadDetailDto,
  event: Extract<ThreadEventEnvelope, { type: 'thread.updated' | 'thread.turn.completed' | 'thread.turn.failed' }>,
): ThreadDetailDto {
  const { thread, turns } = detail;
  const turnId = event.payload.turnId;
  const latest = turns.at(-1);
  if (event.threadId !== thread.id || !turnId || (thread.activeTurnId ?? latest?.id) !== turnId) return detail;
  if (event.type === 'thread.turn.failed' && event.payload.willRetry) return detail;
  const reported = event.type === 'thread.turn.failed' ? 'failed' : event.payload.status;
  const status = reported === 'idle' ? 'completed' : reported;
  if (status !== 'interrupted' && status !== 'completed' && status !== 'failed' && status !== 'recovering') return detail;
  if (isTerminalStatus(latest?.status) && latest?.id === turnId &&
    (status === 'recovering' || event.type !== 'thread.updated')) return detail;
  const error = event.type !== 'thread.updated' ? event.payload.error :
    status === 'failed' || status === 'recovering' ? thread.lastError : null;
  const completedAt = status === 'recovering' ? null : event.timestamp;
  return {
    ...detail,
    thread: {
      ...thread,
      status: status === 'completed' ? 'idle' : status,
      activeTurnId: null,
      lastError: error,
      lastTurnCompletedAt: completedAt ?? thread.lastTurnCompletedAt,
    },
    turns: turns.map(turn => turn.id === turnId ? { ...turn, status, completedAt, error } : turn),
  };
}

function turnLatestActivityMs(turn: ThreadDetailDto['turns'][number] | undefined): number {
  if (!turn) return -1;
  let latest = -1;
  const consider = (value: string | null | undefined) => {
    const ms = parseTimestampMs(value);
    if (Number.isFinite(ms) && ms > latest) latest = ms;
  };
  consider(turn.startedAt);
  consider(turn.completedAt);
  for (const item of turn.items) {
    consider(item.createdAt);
    consider((item as { updatedAt?: string | null }).updatedAt);
  }
  const segments = (turn as { activity?: { segments?: Array<{ startedAt?: string | null; endedAt?: string | null }> } | null }).activity?.segments;
  if (Array.isArray(segments)) {
    for (const segment of segments) {
      consider(segment.startedAt);
      consider(segment.endedAt);
    }
  }
  return latest;
}

function turnWorkProgress(turn: ThreadDetailDto['turns'][number] | undefined) {
  if (!turn) return { totalItems: 0, textChars: 0 };
  const totalItems =
    turn.items.length +
    (turn.deferredItemCount ?? 0) +
    (turn.earlierItemCount ?? 0);
  let textChars = 0;
  for (const item of turn.items) {
    textChars += item.text.length + (item.detailText?.length ?? 0);
  }
  return { totalItems, textChars };
}

/**
 * Compare two detail snapshots of the same thread.
 * Returns > 0 when `incoming` is newer than `current`, < 0 when `incoming` is
 * older (stale) and must not overwrite `current`, and 0 when equal.
 */
export function compareThreadDetailFreshness(
  current: ThreadDetailDto,
  incoming: ThreadDetailDto,
): number {
  const currentLastTurn = current.turns.at(-1);
  const incomingLastTurn = incoming.turns.at(-1);
  if (currentLastTurn && currentLastTurn.id === incomingLastTurn?.id &&
    isTerminalStatus(currentLastTurn.status) && !isTerminalStatus(incomingLastTurn.status)) return -1;
  const currentUpdated = parseTimestampMs(current.thread.updatedAt);
  const incomingUpdated = parseTimestampMs(incoming.thread.updatedAt);
  if (
    Number.isFinite(currentUpdated) &&
    Number.isFinite(incomingUpdated) &&
    incomingUpdated !== currentUpdated
  ) {
    return incomingUpdated > currentUpdated ? 1 : -1;
  }

  const currentCount = current.totalTurnCount ?? current.turns.length;
  const incomingCount = incoming.totalTurnCount ?? incoming.turns.length;
  if (incomingCount !== currentCount) {
    return incomingCount > currentCount ? 1 : -1;
  }

  if (
    currentLastTurn &&
    incomingLastTurn &&
    currentLastTurn.id === incomingLastTurn.id
  ) {
    const currentTerminal = isTerminalStatus(currentLastTurn.status);
    const incomingTerminal = isTerminalStatus(incomingLastTurn.status);
    if (incomingTerminal !== currentTerminal) {
      return incomingTerminal ? 1 : -1;
    }

    const currentActivity = turnLatestActivityMs(currentLastTurn);
    const incomingActivity = turnLatestActivityMs(incomingLastTurn);
    if (incomingActivity !== currentActivity) {
      return incomingActivity > currentActivity ? 1 : -1;
    }

    const currentProgress = turnWorkProgress(currentLastTurn);
    const incomingProgress = turnWorkProgress(incomingLastTurn);
    if (incomingProgress.totalItems !== currentProgress.totalItems) {
      return incomingProgress.totalItems > currentProgress.totalItems ? 1 : -1;
    }
    if (incomingProgress.textChars !== currentProgress.textChars) {
      return incomingProgress.textChars > currentProgress.textChars ? 1 : -1;
    }
  }

  const currentCompleted = parseTimestampMs(current.thread.lastTurnCompletedAt);
  const incomingCompleted = parseTimestampMs(incoming.thread.lastTurnCompletedAt);
  if (
    Number.isFinite(currentCompleted) &&
    Number.isFinite(incomingCompleted) &&
    incomingCompleted !== currentCompleted
  ) {
    return incomingCompleted > currentCompleted ? 1 : -1;
  }

  const currentStarted = parseTimestampMs(current.thread.lastTurnStartedAt);
  const incomingStarted = parseTimestampMs(incoming.thread.lastTurnStartedAt);
  if (
    Number.isFinite(currentStarted) &&
    Number.isFinite(incomingStarted) &&
    incomingStarted !== currentStarted
  ) {
    return incomingStarted > currentStarted ? 1 : -1;
  }

  return 0;
}

/**
 * Merge an incoming thread detail response monotonically so an out-of-order read
 * or slow resume response never overwrites newer state.
 */
export function mergeMonotonicThreadDetail(
  current: ThreadDetailDto | null,
  incoming: ThreadDetailDto,
  options: { fromResume?: boolean; authoritative?: boolean } = {},
): { detail: ThreadDetailDto; accepted: boolean } {
  if (!current || current.thread.id !== incoming.thread.id || options.authoritative) {
    return { detail: incoming, accepted: true };
  }
  const freshness = compareThreadDetailFreshness(current, incoming);
  if (freshness >= 0) {
    return { detail: incoming, accepted: true };
  }
  // An older response from a parallel resume still establishes harness connectivity
  // without rolling back newer turns, items, or timestamps.
  if (options.fromResume && incoming.thread.isLoaded && !current.thread.isLoaded) {
    const recovered =
      current.thread.status === 'recovering' && incoming.thread.status !== 'recovering';
    return {
      detail: {
        ...current,
        thread: {
          ...current.thread,
          isLoaded: true,
          ...(recovered
            ? {
                status: incoming.thread.status,
                lastError: incoming.thread.lastError,
              }
            : {}),
        },
      },
      accepted: false,
    };
  }
  return { detail: current, accepted: false };
}

function goalKey(goal: NonNullable<ThreadDetailDto['goal']>) {
  return `${goal.threadId}:${goal.objective}:${goal.createdAt}`;
}

function mergeGoalEntry(
  existing: NonNullable<ThreadDetailDto['goal']>,
  incoming: NonNullable<ThreadDetailDto['goal']>,
) {
  const existingUpdatedAt = Date.parse(existing.updatedAt) || 0;
  const incomingUpdatedAt = Date.parse(incoming.updatedAt) || 0;
  const latest = incomingUpdatedAt >= existingUpdatedAt ? incoming : existing;
  const fallback = latest === incoming ? existing : incoming;
  return {
    ...latest,
    localGoalId: latest.localGoalId ?? fallback.localGoalId ?? null,
  };
}

export function normalizeGoalHistory(
  goals: NonNullable<ThreadDetailDto['goalHistory']>,
) {
  const byKey = new Map<string, NonNullable<ThreadDetailDto['goal']>>();
  for (const goal of goals) {
    const key = goalKey(goal);
    const existing = byKey.get(key);
    byKey.set(key, existing ? mergeGoalEntry(existing, goal) : goal);
  }
  return [...byKey.values()].sort(
    (left, right) => Date.parse(right.updatedAt) - Date.parse(left.updatedAt),
  );
}

export function mergeGoalHistory(
  existing: NonNullable<ThreadDetailDto['goalHistory']>,
  goal: NonNullable<ThreadDetailDto['goal']>,
) {
  return normalizeGoalHistory([goal, ...existing]);
}

export function getReasoningEffortAvailability(
  modelOptions: ModelOptionDto[],
  model: string | null,
) {
  if (!model) {
    return null;
  }

  const matchedModel = modelOptions.find((entry) => entry.model === model);
  if (!matchedModel) {
    return null;
  }

  return matchedModel.supportedReasoningEfforts.length > 1;
}

export function createClientRequestId() {
  if (
    typeof crypto !== 'undefined' &&
    typeof crypto.randomUUID === 'function'
  ) {
    return crypto.randomUUID();
  }

  return `client-${Date.now()}-${Math.random().toString(16).slice(2, 10)}`;
}

export function turnHasUserMessage(
  turn: ThreadDetailDto['turns'][number] | undefined,
  prompt: string,
) {
  return (
    turn?.items.some(
      (item) =>
        item.kind === 'userMessage' && item.text.trim() === prompt.trim(),
    ) ?? false
  );
}

const PHOTO_PLACEHOLDER_PATTERN = /\s*\[(?:PHOTO\s+[^\]]+|localImage)\]\s*/g;

export function promptHasPhotoPlaceholder(prompt: string) {
  return /\[(?:PHOTO\s+[^\]]+|localImage)\]/.test(prompt);
}

function promptWithoutPhotoTokens(prompt: string) {
  return prompt
    .replace(PHOTO_PLACEHOLDER_PATTERN, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

export function turnHasPhotoPromptText(
  turn: ThreadDetailDto['turns'][number] | undefined,
  prompt: string,
) {
  const normalizedPrompt = promptWithoutPhotoTokens(prompt);
  if (!normalizedPrompt) {
    return false;
  }

  return (
    turn?.items.some(
      (item) =>
        item.kind === 'userMessage' &&
        promptWithoutPhotoTokens(item.text) === normalizedPrompt,
    ) ?? false
  );
}

export function turnHasPhotoAttachment(
  turn: ThreadDetailDto['turns'][number] | undefined,
) {
  return (
    turn?.items.some(
      (item) =>
        item.kind === 'userMessage' &&
        /\[(?:PHOTO\s+\.\/\.temp\/threads\/[^\]]+|localImage)\]/.test(
          item.text,
        ),
    ) ?? false
  );
}

export function findTurnWithUserMessage(
  turns: ThreadDetailDto['turns'],
  prompt: string,
) {
  return (
    turns.find((turn) => turnHasUserMessage(turn, prompt)) ??
    (promptHasPhotoPlaceholder(prompt)
      ? (turns.find((turn) => turnHasPhotoPromptText(turn, prompt)) ?? null)
      : null)
  );
}

export function findMaterializedOptimisticTurn(
  turns: ThreadDetailDto['turns'],
  optimistic: { id: string; serverTurnId: string | null; prompt: string },
) {
  return (
    turns.find((turn) => {
      const matchesAuthoritativeId =
        (optimistic.serverTurnId !== null &&
          turn.id === optimistic.serverTurnId) ||
        turn.id === optimistic.id;
      if (
        matchesAuthoritativeId &&
        turn.items.some((item) => item.kind === 'userMessage')
      ) {
        return true;
      }

      return (
        turnHasUserMessage(turn, optimistic.prompt) ||
        (promptHasPhotoPlaceholder(optimistic.prompt) &&
          (turnHasPhotoPromptText(turn, optimistic.prompt) ||
            turnHasPhotoAttachment(turn)))
      );
    }) ?? null
  );
}

export function mergeTurnTokenUsage(
  turns: ThreadDetailDto['turns'],
  turnId: string,
  tokenUsage: ThreadTurnTokenUsageDto,
  priceEstimate: ThreadTurnPriceEstimateDto | null,
  metadata: Partial<Pick<ThreadDetailDto['turns'][number], 'model' | 'reasoningEffort' | 'reasoningEffortAvailable'>> = {},
) {
  let changed = false;
  const nextTurns = turns.map((turn) => {
    if (turn.id !== turnId) {
      return turn;
    }

    changed = true;
    return {
      ...turn,
      ...metadata,
      tokenUsage,
      priceEstimate,
    };
  });

  return changed ? nextTurns : turns;
}

// A manual compact finishes outside a running turn. Both the HTTP response
// and the socket deliver its item, in either order, on the preceding turn.
export function appendManualCompaction(detail: ThreadDetailDto, item: ThreadHistoryItemDto): ThreadDetailDto {
  const turn = detail.turns.find(entry => entry.id === item.sourceTurnId);
  if (!turn || turn.items.some(entry => entry.id === item.id)) return detail;
  return { ...detail, turns: detail.turns.map(entry => entry === turn
    ? { ...entry, items: [...entry.items, item] } : entry) };
}

// A plain usage update says nothing about categories: the last analysis stays, and
// the context panel says so when the total has moved on from it.
export function mergeThreadContextUsage(
  current: ThreadDto['contextUsage'],
  next: NonNullable<ThreadDto['contextUsage']>,
): NonNullable<ThreadDto['contextUsage']> {
  return next.availability === 'unavailable' || next.details || !current?.details ? next : { ...next, details: current.details };
}

// Older supervisors expose Codex's last request in turn usage but omit the
// thread context DTO. Keep those devices useful during a rolling upgrade.
export function resolveThreadContextUsage(detail: Pick<ThreadDetailDto, 'thread' | 'turns'>): ThreadDto['contextUsage'] {
  if (detail.thread.contextUsage) return detail.thread.contextUsage;
  for (const turn of [...detail.turns].reverse()) {
    const usage = turn.tokenUsage;
    const size = usage?.modelContextWindow;
    const used = usage?.last?.totalTokens;
    if (typeof size !== 'number' || !Number.isFinite(size) || size <= 0 || typeof used !== 'number' || !Number.isFinite(used) || used < 0) continue;
    return { availability:'available', tokensInContextWindow:used, modelContextWindow:size,
      remainingPercent:Math.round(100 * Math.max(0,size-used)/size),
      updatedAt:turn.completedAt ?? turn.startedAt ?? detail.thread.updatedAt };
  }
  return detail.thread.contextUsage;
}

/** The running turn's plan after a detail answer. A device that does not send the
    plan in it (older ones, DSH) keeps what its events said, as long as that turn
    still runs; an answer read before the newest event does not step back. */
export function latestLivePlan(current: ThreadLivePlanDto | null, answered: ThreadLivePlanDto | null, activeTurnId: string | null) {
  const running = current && current.turnId === activeTurnId ? current : null;
  if (!running || !answered || answered.turnId !== running.turnId) return answered ?? running;
  return Date.parse(answered.updatedAt) >= Date.parse(running.updatedAt) ? answered : running;
}
