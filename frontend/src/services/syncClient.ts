/**
 * [PWA 공통 `/api/sync/v1/*` 동기화 엔진 및 충돌 해결]
 *
 * HTTP 전송 계층(`syncHttpClient.ts`)과 분리되어 스냅샷·증분 변경·충돌 판정 규칙을
 * 단일 구현(`reconcileRemoteMarkdown`)으로 공유합니다.
 */

import type {
  OfflineConflictRecord,
  OfflineDocumentRecord,
  OfflineOutboxRecord,
  OfflineSyncMeta,
  OfflineSyncStore,
} from './offlineSyncStore'
import { SyncAuthExpiredError, type ChangesPageDto, type SyncApiClient } from './syncHttpClient'

export {
  HttpSyncApiClient,
  SyncAuthExpiredError,
  type ChangesPageDto,
  type ChangesResult,
  type OperationSubmitResult,
  type RegisterDeviceDto,
  type SnapshotPageDto,
  type SyncApiClient,
  type SyncChangeEventDto,
  type SyncConflictErrorDetails,
  type SyncEntityDto,
  type SyncOperationReceiptDto,
} from './syncHttpClient'

export interface PwaSyncOutcome {
  pulled: number
  pushed: number
  conflicts: number
  resnapshotted: boolean
  lastSeq: number
}

function nowIso(): string {
  return new Date().toISOString()
}

function generateOperationId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID()
  }
  const hex = () =>
    Math.floor(Math.random() * 0xffffffff)
      .toString(16)
      .padStart(8, '0')
  return `${hex()}-${hex().slice(0, 4)}-4${hex().slice(1, 4)}-a${hex().slice(1, 4)}-${hex()}${hex().slice(0, 4)}`
}

/**
 * 오프라인 상태에서 캐시된 문서를 로컬 편집하고 동기화 outbox에 영속 기록한다.
 */
export async function saveOfflineDocumentEdit(
  store: OfflineSyncStore,
  entityId: string,
  newContent: string,
): Promise<OfflineDocumentRecord> {
  const existing = await store.getDocument(entityId)
  if (!existing) {
    throw new Error('오프라인 저장소에서 해당 문서를 찾을 수 없습니다.')
  }
  const timestamp = nowIso()
  const updated: OfflineDocumentRecord = {
    ...existing,
    content: newContent,
    localDirty: true,
    updatedAt: timestamp,
  }
  const entry: OfflineOutboxRecord = {
    operationId: generateOperationId(),
    entityId: existing.entityId,
    path: existing.path,
    op: 'replace',
    baseRevision: existing.revision,
    baseHash: existing.contentHash,
    contentUtf8: newContent,
    createdAt: timestamp,
  }
  await store.saveDocumentAndOutboxAtomic(updated, entry)
  return updated
}

/**
 * 충돌을 사용자 선택(`keep_local` 또는 `accept_server`)으로 해결한다.
 */
export async function resolveOfflineConflict(
  store: OfflineSyncStore,
  entityId: string,
  resolution: 'keep_local' | 'accept_server',
): Promise<void> {
  const conflicts = await store.listConflicts()
  const conflict = conflicts.find((item) => item.entityId === entityId)
  if (!conflict) return

  const existing = await store.getDocument(entityId)
  const timestamp = nowIso()
  const serverRev = conflict.serverRevision ?? existing?.revision ?? 1
  const serverHash = conflict.serverHash ?? existing?.contentHash ?? ''

  await store.deleteOutboxByEntityId(entityId)
  if (resolution === 'accept_server' && conflict.serverContent !== null) {
    await store.putDocument({
      entityId,
      path: conflict.path,
      revision: serverRev,
      contentHash: serverHash,
      content: conflict.serverContent,
      pinned: existing?.pinned ?? true,
      localDirty: false,
      updatedAt: timestamp,
    })
  } else {
    const localContent = existing?.content ?? conflict.localContent
    await store.putDocument({
      entityId,
      path: conflict.path,
      revision: serverRev,
      contentHash: serverHash,
      content: localContent,
      pinned: existing?.pinned ?? true,
      localDirty: true,
      updatedAt: timestamp,
    })
    await store.putOutbox({
      operationId: generateOperationId(),
      entityId,
      path: conflict.path,
      op: 'replace',
      baseRevision: serverRev,
      baseHash: serverHash,
      contentUtf8: localContent,
      createdAt: timestamp,
    })
  }
  await store.deleteConflict(entityId)
}

/**
 * PWA 오프라인 저장소와 중앙 `/api/sync/v1/*` 서버 간 전체 동기화 사이클을 실행한다.
 */
export async function runPwaSyncCycle(options: {
  store: OfflineSyncStore
  client: SyncApiClient
  deviceName?: string
  selectedPaths?: ReadonlySet<string>
}): Promise<PwaSyncOutcome> {
  const { store, client, deviceName = 'KnowledgeOS-PWA', selectedPaths } = options
  let meta = await ensureRegisteredDevice(store, client, deviceName)
  // 브라우저 PWA는 장기 deviceToken을 IndexedDB에 저장하지 않고 deviceId + HttpOnly 세션 쿠키로 인증합니다.
  const deviceAuth = meta.deviceId
  if (!deviceAuth) throw new SyncAuthExpiredError()

  let pulled = 0
  let conflicts = 0
  let resnapshotted = false

  if (!meta.logGeneration) {
    const res = await applySnapshot(store, client, deviceAuth, meta, selectedPaths)
    pulled += res.pulled
    conflicts += res.conflicts
    meta = res.meta
    // 다중 페이지 스냅샷 순회 도중 다른 기기가 기록한 변경분을 첫 페이지 커서부터 이어받는다.
    if (res.hadMultiplePages) {
      const catchup = await pullAllChanges(store, client, deviceAuth, meta, selectedPaths)
      pulled += catchup.pulled
      conflicts += catchup.conflicts
      resnapshotted = resnapshotted || catchup.resnapshotted
      meta = catchup.meta
    }
  } else {
    const pull = await pullAllChanges(store, client, deviceAuth, meta, selectedPaths)
    pulled += pull.pulled
    conflicts += pull.conflicts
    resnapshotted = resnapshotted || pull.resnapshotted
    meta = pull.meta
  }

  const pushResult = await flushPendingOutbox(store, client, deviceAuth)
  if (pushResult.pushed > 0 && meta.logGeneration) {
    const afterPush = await pullAllChanges(store, client, deviceAuth, meta, selectedPaths)
    pulled += afterPush.pulled
    conflicts += afterPush.conflicts
    resnapshotted = resnapshotted || afterPush.resnapshotted
    meta = afterPush.meta
  }
  return {
    pulled,
    pushed: pushResult.pushed,
    conflicts: conflicts + pushResult.conflicts,
    resnapshotted,
    lastSeq: meta.lastSeq,
  }
}

async function ensureRegisteredDevice(
  store: OfflineSyncStore,
  client: SyncApiClient,
  deviceName: string,
): Promise<OfflineSyncMeta> {
  const existing = await store.getMeta()
  if (existing?.deviceId) {
    if (existing.deviceToken !== null) {
      const scrubbed: OfflineSyncMeta = {
        ...existing,
        deviceToken: null,
        updatedAt: nowIso(),
      }
      await store.putMeta(scrubbed)
      return scrubbed
    }
    return existing
  }
  const registered = await client.registerDevice(deviceName)
  const next: OfflineSyncMeta = {
    key: 'sync',
    syncVaultId: registered.sync_vault_id,
    logGeneration: null,
    lastSeq: 0,
    deviceId: registered.device_id,
    deviceToken: null,
    updatedAt: nowIso(),
  }
  await store.putMeta(next)
  return next
}

const MAX_SNAPSHOT_GENERATION_RETRIES = 3

async function applySnapshot(
  store: OfflineSyncStore,
  client: SyncApiClient,
  deviceToken: string,
  meta: OfflineSyncMeta,
  selectedPaths?: ReadonlySet<string>,
): Promise<{
  pulled: number
  conflicts: number
  hadMultiplePages: boolean
  meta: OfflineSyncMeta
}> {
  for (let attempt = 0; attempt < MAX_SNAPSHOT_GENERATION_RETRIES; attempt += 1) {
    let pulled = 0
    let conflicts = 0
    let pageCount = 0
    let afterEntityId: string | undefined
    let baseSyncVaultId: string | null = null
    let baseLogGeneration: string | null = null
    // 첫 페이지의 가장 보수적인 snapshot_cursor를 유지해 페이지 순회 도중 다른 기기의 변경을 놓치지 않는다.
    let baseCursor: number | null = null
    let generationChanged = false
    const seenEntityIds = new Set<string>()

    for (;;) {
      const page = await client.getSnapshot(deviceToken, afterEntityId)
      pageCount += 1
      if (baseSyncVaultId === null || baseLogGeneration === null) {
        baseSyncVaultId = page.sync_vault_id
        baseLogGeneration = page.log_generation
        baseCursor = page.snapshot_cursor
      } else if (
        baseSyncVaultId !== page.sync_vault_id ||
        baseLogGeneration !== page.log_generation
      ) {
        generationChanged = true
        break
      } else if (baseCursor !== null) {
        baseCursor = Math.min(baseCursor, page.snapshot_cursor)
      }

      for (const entity of page.entities) {
        if (entity.deleted || entity.kind !== 'markdown' || !entity.content_hash) continue
        seenEntityIds.add(entity.entity_id)
        const outcome = await reconcileRemoteMarkdown({
          store,
          client,
          deviceToken,
          entityId: entity.entity_id,
          path: entity.path,
          revision: entity.revision,
          contentHash: entity.content_hash,
          updatedAt: entity.updated_at,
          conflictReason: 'concurrent offline edit during snapshot',
          selectedPaths,
        })
        if (outcome === 'pulled') pulled += 1
        else if (outcome === 'conflict') conflicts += 1
      }

      if (!page.next_after_entity_id) {
        break
      }
      if (page.next_after_entity_id === afterEntityId) {
        throw new Error('Snapshot pagination cursor did not advance')
      }
      afterEntityId = page.next_after_entity_id
    }

    if (generationChanged) {
      continue
    }

    // 서버 스냅샷은 삭제 항목을 제외하므로 기존 캐시에만 남은 항목을 정리·격리한다.
    const existingDocs = await store.listDocuments()
    const outboxEntityIds = new Set((await store.listOutbox()).map((o) => o.entityId))
    for (const existing of existingDocs) {
      if (seenEntityIds.has(existing.entityId)) continue
      if (existing.localDirty || outboxEntityIds.has(existing.entityId)) {
        await store.putConflict({
          entityId: existing.entityId,
          path: existing.path,
          reason: 'remote deleted before resnapshot while local offline edit pending',
          localContent: existing.content,
          serverRevision: null,
          serverHash: null,
          serverContent: null,
          createdAt: nowIso(),
        })
        conflicts += 1
      } else {
        await store.deleteDocument(existing.entityId)
      }
    }

    const nextMeta: OfflineSyncMeta = {
      ...meta,
      syncVaultId: baseSyncVaultId,
      logGeneration: baseLogGeneration,
      lastSeq: baseCursor ?? 0,
      updatedAt: nowIso(),
    }
    await store.putMeta(nextMeta)
    return { pulled, conflicts, hadMultiplePages: pageCount > 1, meta: nextMeta }
  }

  throw new Error('Snapshot log generation changed repeatedly during pagination')
}

async function pullAllChanges(
  store: OfflineSyncStore,
  client: SyncApiClient,
  deviceToken: string,
  initialMeta: OfflineSyncMeta,
  selectedPaths?: ReadonlySet<string>,
): Promise<{ pulled: number; conflicts: number; resnapshotted: boolean; meta: OfflineSyncMeta }> {
  let meta = initialMeta
  let pulled = 0
  let conflicts = 0
  let resnapshotted = false

  for (;;) {
    if (!meta.logGeneration) break
    const changeResult = await client.getChanges(deviceToken, meta.lastSeq, meta.logGeneration)
    if (changeResult.kind === 'resnapshot_required') {
      resnapshotted = true
      const snap = await applySnapshot(store, client, deviceToken, meta, selectedPaths)
      pulled += snap.pulled
      conflicts += snap.conflicts
      meta = snap.meta
      if (snap.hadMultiplePages) {
        continue
      }
      break
    }

    const prevSeq = meta.lastSeq
    const applied = await applyChangesPage(
      store,
      client,
      deviceToken,
      meta,
      changeResult.page,
      selectedPaths,
    )
    pulled += applied.pulled
    conflicts += applied.conflicts
    meta = applied.meta

    if (!changeResult.page.has_more || changeResult.page.next_cursor <= prevSeq) {
      break
    }
  }

  return { pulled, conflicts, resnapshotted, meta }
}

async function applyChangesPage(
  store: OfflineSyncStore,
  client: SyncApiClient,
  deviceToken: string,
  meta: OfflineSyncMeta,
  page: ChangesPageDto,
  selectedPaths?: ReadonlySet<string>,
): Promise<{ pulled: number; conflicts: number; meta: OfflineSyncMeta }> {
  let pulled = 0
  let conflicts = 0

  for (const ev of page.events) {
    if (ev.kind !== 'markdown') continue
    if (ev.deleted) {
      const existing = await store.getDocument(ev.entity_id)
      if (existing?.localDirty) {
        await store.putConflict({
          entityId: ev.entity_id,
          path: ev.path,
          reason: 'remote deleted while local offline edit pending',
          localContent: existing.content,
          serverRevision: ev.revision,
          serverHash: ev.content_hash ?? null,
          serverContent: null,
          createdAt: nowIso(),
        })
        conflicts += 1
      } else if (existing) {
        await store.deleteDocument(ev.entity_id)
      }
      continue
    }
    if (!ev.content_hash) continue
    const outcome = await reconcileRemoteMarkdown({
      store,
      client,
      deviceToken,
      entityId: ev.entity_id,
      path: ev.path,
      revision: ev.revision,
      contentHash: ev.content_hash,
      updatedAt: ev.recorded_at,
      conflictReason: 'concurrent offline edit conflict',
      selectedPaths,
    })
    if (outcome === 'pulled') pulled += 1
    else if (outcome === 'conflict') conflicts += 1
  }

  const nextMeta: OfflineSyncMeta = {
    ...meta,
    syncVaultId: page.sync_vault_id,
    logGeneration: page.log_generation,
    lastSeq: page.next_cursor,
    updatedAt: nowIso(),
  }
  await store.putMeta(nextMeta)
  return { pulled, conflicts, meta: nextMeta }
}

/**
 * 스냅샷과 증분 변경이 공유하는 원격 Markdown 갱신 및 충돌 보존 판정 규칙입니다.
 */
async function reconcileRemoteMarkdown(params: {
  store: OfflineSyncStore
  client: SyncApiClient
  deviceToken: string
  entityId: string
  path: string
  revision: number
  contentHash: string
  updatedAt: string
  conflictReason: string
  selectedPaths?: ReadonlySet<string>
}): Promise<'pulled' | 'conflict' | 'skipped'> {
  const {
    store,
    client,
    deviceToken,
    entityId,
    path,
    revision,
    contentHash,
    updatedAt,
    conflictReason,
    selectedPaths,
  } = params
  const existing = await store.getDocument(entityId)
  if (selectedPaths && !selectedPaths.has(path) && !existing) return 'skipped'

  if (
    existing?.localDirty &&
    existing.revision === revision &&
    existing.contentHash === contentHash
  ) {
    return 'skipped'
  }

  const serverText = await client.getBlobText(deviceToken, entityId, contentHash)
  if (existing?.localDirty && existing.content !== serverText) {
    await store.putConflict({
      entityId,
      path,
      reason: conflictReason,
      localContent: existing.content,
      serverRevision: revision,
      serverHash: contentHash,
      serverContent: serverText,
      createdAt: nowIso(),
    })
    return 'conflict'
  }

  await store.putDocument({
    entityId,
    path,
    revision,
    contentHash,
    content: serverText,
    pinned: existing?.pinned ?? (selectedPaths ? selectedPaths.has(path) : true),
    localDirty: false,
    updatedAt,
  })
  return 'pulled'
}

async function flushPendingOutbox(
  store: OfflineSyncStore,
  client: SyncApiClient,
  deviceToken: string,
): Promise<{ pushed: number; conflicts: number }> {
  const currentConflicts = new Set((await store.listConflicts()).map((c) => c.entityId))
  const outbox = await store.listOutbox()
  let pushed = 0
  let conflicts = 0

  for (const entry of outbox) {
    if (currentConflicts.has(entry.entityId)) continue
    const opPayload =
      entry.op === 'create'
        ? {
            op: 'create',
            entity_id: entry.entityId,
            kind: 'markdown',
            path: entry.path,
            content_utf8: entry.contentUtf8,
          }
        : {
            op: 'replace',
            entity_id: entry.entityId,
            base_revision: entry.baseRevision,
            base_hash: entry.baseHash,
            content_utf8: entry.contentUtf8,
          }

    const submit = await client.submitOperation(deviceToken, entry.operationId, opPayload)
    if (submit.kind === 'ok') {
      pushed += 1
      // 전송 영수증으로 lastSeq를 앞당기지 않는다(다른 기기 중간 시퀀스 건너뛰기 방지).
      // 작업 ID별로 반영하여 전송 도중 후속 편집이 생겼으면 localDirty=true와 새 outbox를 보존한다.
      await store.applyPushReceiptAtomic({
        operationId: entry.operationId,
        entityId: entry.entityId,
        revision: submit.receipt.revision,
        contentHash: submit.receipt.content_hash ?? null,
        updatedAt: nowIso(),
      })
    } else {
      conflicts += 1
      let serverContent: string | null = null
      if (submit.details.current_hash) {
        try {
          serverContent = await client.getBlobText(
            deviceToken,
            entry.entityId,
            submit.details.current_hash,
          )
        } catch {
          serverContent = null
        }
      }
      const latestOutbox = await store.listOutbox()
      const newerEntry = latestOutbox.find(
        (item) => item.entityId === entry.entityId && item.operationId !== entry.operationId,
      )
      const latestDoc = await store.getDocument(entry.entityId)
      const conflict: OfflineConflictRecord = {
        entityId: entry.entityId,
        path: submit.details.current_path ?? entry.path,
        reason: submit.details.reason ?? 'sync_conflict',
        localContent: newerEntry?.contentUtf8 ?? latestDoc?.content ?? entry.contentUtf8,
        serverRevision: submit.details.current_revision ?? null,
        serverHash: submit.details.current_hash ?? null,
        serverContent,
        createdAt: nowIso(),
      }
      await store.putConflict(conflict)
      await store.deleteOutboxByOperationId(entry.operationId)
    }
  }

  return { pushed, conflicts }
}
