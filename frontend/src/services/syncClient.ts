/**
 * [PWA 공통 `/api/sync/v1/*` 동기화 클라이언트 및 오프라인 엔진]
 *
 * 데스크톱(`apps/desktop`)과 동일한 `/api/sync/v1/{devices,snapshot,changes,operations,blobs}` 계약을 사용해
 * 브라우저 IndexedDB(`OfflineSyncStore`)와 중앙 서버 간 양방향 동기화·충돌 보존·재스냅샷 복구를 수행한다.
 */

import type {
  OfflineConflictRecord,
  OfflineDocumentRecord,
  OfflineOutboxRecord,
  OfflineSyncMeta,
  OfflineSyncStore,
} from './offlineSyncStore'

export interface SyncEntityDto {
  entity_id: string
  kind: 'markdown' | 'attachment' | 'folder' | 'knowledge_object'
  path: string
  revision: number
  content_hash?: string
  size_bytes: number
  deleted: boolean
  updated_at: string
}

export interface SyncChangeEventDto {
  seq: number
  entity_id: string
  kind: 'markdown' | 'attachment' | 'folder' | 'knowledge_object'
  path: string
  revision: number
  content_hash?: string
  size_bytes: number
  deleted: boolean
  recorded_at: string
}

export interface RegisterDeviceDto {
  sync_vault_id: string
  log_generation: string
  device_id: string
  device_token: string
  account_id: string
  device_name: string
}

export interface SnapshotPageDto {
  sync_vault_id: string
  log_generation: string
  snapshot_cursor: number
  entities: SyncEntityDto[]
  next_after_entity_id?: string
}

export interface ChangesPageDto {
  sync_vault_id: string
  log_generation: string
  next_cursor: number
  has_more: boolean
  events: SyncChangeEventDto[]
}

export interface SyncOperationReceiptDto {
  operation_id: string
  entity_id: string
  kind: string
  revision: number
  path: string
  content_hash?: string
  deleted: boolean
  change_seq: number
  replayed: boolean
}

export interface SyncConflictErrorDetails {
  reason?: string
  current_revision?: number
  current_hash?: string
  current_path?: string
  deleted?: boolean
}

export type ChangesResult =
  | { kind: 'ok'; page: ChangesPageDto }
  | { kind: 'resnapshot_required'; currentGeneration: string }

export type OperationSubmitResult =
  | { kind: 'ok'; receipt: SyncOperationReceiptDto }
  | { kind: 'conflict'; details: SyncConflictErrorDetails }

export interface SyncApiClient {
  registerDevice(deviceName: string): Promise<RegisterDeviceDto>
  revokeDevice(deviceId: string): Promise<void>
  getSnapshot(deviceToken: string): Promise<SnapshotPageDto>
  getChanges(deviceToken: string, cursor: number, logGeneration: string): Promise<ChangesResult>
  submitOperation(
    deviceToken: string,
    operationId: string,
    operation: Record<string, unknown>,
  ): Promise<OperationSubmitResult>
  getBlobText(deviceToken: string, entityId: string, blobId: string): Promise<string>
}

export class SyncAuthExpiredError extends Error {
  constructor(message = '동기화 기기 인증이 만료되거나 폐기되었습니다.') {
    super(message)
    this.name = 'SyncAuthExpiredError'
  }
}

export class HttpSyncApiClient implements SyncApiClient {
  constructor(private readonly fetchImpl: typeof fetch = fetch) {}

  async registerDevice(deviceName: string): Promise<RegisterDeviceDto> {
    const response = await this.fetchImpl('/api/sync/v1/devices', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ device_name: deviceName }),
    })
    if (!response.ok) {
      throw new Error(`Device registration failed (HTTP ${response.status})`)
    }
    return (await response.json()) as RegisterDeviceDto
  }

  async revokeDevice(deviceId: string): Promise<void> {
    const response = await this.fetchImpl(`/api/sync/v1/devices/${encodeURIComponent(deviceId)}`, {
      method: 'DELETE',
    })
    if (!response.ok && response.status !== 401 && response.status !== 404) {
      throw new Error(`Device revocation failed (HTTP ${response.status})`)
    }
  }

  async getSnapshot(deviceToken: string): Promise<SnapshotPageDto> {
    const response = await this.fetchImpl('/api/sync/v1/snapshot', {
      method: 'GET',
      headers: { Authorization: `Bearer ${deviceToken}` },
      cache: 'no-store',
    })
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (!response.ok) throw new Error(`Snapshot failed (HTTP ${response.status})`)
    return (await response.json()) as SnapshotPageDto
  }

  async getChanges(
    deviceToken: string,
    cursor: number,
    logGeneration: string,
  ): Promise<ChangesResult> {
    const params = new URLSearchParams({
      cursor: String(cursor),
      log_generation: logGeneration,
    })
    const response = await this.fetchImpl(`/api/sync/v1/changes?${params.toString()}`, {
      method: 'GET',
      headers: { Authorization: `Bearer ${deviceToken}` },
      cache: 'no-store',
    })
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (response.status === 409) {
      const body = (await response.json()) as {
        error?: { code?: string; details?: { current_generation?: string } }
      }
      if (body.error?.code === 'resnapshot_required') {
        return {
          kind: 'resnapshot_required',
          currentGeneration: body.error.details?.current_generation ?? '',
        }
      }
    }
    if (!response.ok) throw new Error(`Changes pull failed (HTTP ${response.status})`)
    return { kind: 'ok', page: (await response.json()) as ChangesPageDto }
  }

  async submitOperation(
    deviceToken: string,
    operationId: string,
    operation: Record<string, unknown>,
  ): Promise<OperationSubmitResult> {
    const response = await this.fetchImpl('/api/sync/v1/operations', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${deviceToken}`,
      },
      body: JSON.stringify({ operation_id: operationId, operation }),
    })
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (response.status === 409) {
      const body = (await response.json()) as {
        error?: { details?: SyncConflictErrorDetails }
      }
      return { kind: 'conflict', details: body.error?.details ?? {} }
    }
    if (!response.ok) throw new Error(`Operation submit failed (HTTP ${response.status})`)
    return { kind: 'ok', receipt: (await response.json()) as SyncOperationReceiptDto }
  }

  async getBlobText(deviceToken: string, entityId: string, blobId: string): Promise<string> {
    const params = new URLSearchParams({ entity_id: entityId })
    const response = await this.fetchImpl(
      `/api/sync/v1/blobs/${encodeURIComponent(blobId)}?${params.toString()}`,
      {
        method: 'GET',
        headers: { Authorization: `Bearer ${deviceToken}` },
        cache: 'no-store',
      },
    )
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (!response.ok) throw new Error(`Blob download failed (HTTP ${response.status})`)
    return response.text()
  }
}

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
  await store.putDocument(updated)
  await store.deleteOutboxByEntityId(entityId)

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
  await store.putOutbox(entry)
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
 * `selectedPaths`를 지정하면 해당 경로(또는 이미 로컬에 보관된 문서)만 선택적으로 캐시한다.
 */
export async function runPwaSyncCycle(options: {
  store: OfflineSyncStore
  client: SyncApiClient
  deviceName?: string
  selectedPaths?: ReadonlySet<string>
}): Promise<PwaSyncOutcome> {
  const { store, client, deviceName = 'KnowledgeOS-PWA', selectedPaths } = options
  let meta = await store.getMeta()
  if (!meta?.deviceToken || !meta.deviceId) {
    const registered = await client.registerDevice(deviceName)
    meta = {
      key: 'sync',
      syncVaultId: registered.sync_vault_id,
      logGeneration: null,
      lastSeq: 0,
      deviceId: registered.device_id,
      deviceToken: registered.device_token,
      updatedAt: nowIso(),
    }
    await store.putMeta(meta)
  }

  const deviceToken = meta.deviceToken
  if (!deviceToken) throw new SyncAuthExpiredError()

  let pulled = 0
  let conflicts = 0
  let resnapshotted = false

  if (!meta.logGeneration) {
    const res = await applySnapshot(store, client, deviceToken, meta, selectedPaths)
    pulled += res.pulled
    conflicts += res.conflicts
    meta = res.meta
  } else {
    const changeResult = await client.getChanges(deviceToken, meta.lastSeq, meta.logGeneration)
    if (changeResult.kind === 'resnapshot_required') {
      resnapshotted = true
      const res = await applySnapshot(store, client, deviceToken, meta, selectedPaths)
      pulled += res.pulled
      conflicts += res.conflicts
      meta = res.meta
    } else {
      const res = await applyChangesPage(
        store,
        client,
        deviceToken,
        meta,
        changeResult.page,
        selectedPaths,
      )
      pulled += res.pulled
      conflicts += res.conflicts
      meta = res.meta
    }
  }

  const currentConflicts = new Set((await store.listConflicts()).map((c) => c.entityId))
  const outbox = await store.listOutbox()
  let pushed = 0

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
      await store.deleteOutboxByOperationId(entry.operationId)
      const doc = await store.getDocument(entry.entityId)
      if (doc) {
        await store.putDocument({
          ...doc,
          revision: submit.receipt.revision,
          contentHash: submit.receipt.content_hash ?? doc.contentHash,
          localDirty: false,
          updatedAt: nowIso(),
        })
      }
      if (submit.receipt.change_seq > meta.lastSeq) {
        meta = { ...meta, lastSeq: submit.receipt.change_seq, updatedAt: nowIso() }
        await store.putMeta(meta)
      }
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
      const conflict: OfflineConflictRecord = {
        entityId: entry.entityId,
        path: submit.details.current_path ?? entry.path,
        reason: submit.details.reason ?? 'sync_conflict',
        localContent: entry.contentUtf8,
        serverRevision: submit.details.current_revision ?? null,
        serverHash: submit.details.current_hash ?? null,
        serverContent,
        createdAt: nowIso(),
      }
      await store.putConflict(conflict)
      await store.deleteOutboxByOperationId(entry.operationId)
    }
  }

  return {
    pulled,
    pushed,
    conflicts,
    resnapshotted,
    lastSeq: meta.lastSeq,
  }
}

async function applySnapshot(
  store: OfflineSyncStore,
  client: SyncApiClient,
  deviceToken: string,
  meta: OfflineSyncMeta,
  selectedPaths?: ReadonlySet<string>,
): Promise<{ pulled: number; conflicts: number; meta: OfflineSyncMeta }> {
  const page = await client.getSnapshot(deviceToken)
  let pulled = 0
  let conflicts = 0

  for (const entity of page.entities) {
    if (entity.deleted || entity.kind !== 'markdown' || !entity.content_hash) continue
    const existing = await store.getDocument(entity.entity_id)
    if (selectedPaths && !selectedPaths.has(entity.path) && !existing) continue

    const serverText = await client.getBlobText(deviceToken, entity.entity_id, entity.content_hash)
    if (existing?.localDirty) {
      if (existing.revision === entity.revision && existing.contentHash === entity.content_hash) {
        continue
      }
      if (existing.content !== serverText) {
        await store.putConflict({
          entityId: entity.entity_id,
          path: entity.path,
          reason: 'concurrent offline edit during snapshot',
          localContent: existing.content,
          serverRevision: entity.revision,
          serverHash: entity.content_hash,
          serverContent: serverText,
          createdAt: nowIso(),
        })
        conflicts += 1
        continue
      }
    }

    await store.putDocument({
      entityId: entity.entity_id,
      path: entity.path,
      revision: entity.revision,
      contentHash: entity.content_hash,
      content: serverText,
      pinned: selectedPaths ? selectedPaths.has(entity.path) : true,
      localDirty: false,
      updatedAt: entity.updated_at,
    })
    pulled += 1
  }

  const nextMeta: OfflineSyncMeta = {
    ...meta,
    syncVaultId: page.sync_vault_id,
    logGeneration: page.log_generation,
    lastSeq: page.snapshot_cursor,
    updatedAt: nowIso(),
  }
  await store.putMeta(nextMeta)
  return { pulled, conflicts, meta: nextMeta }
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
    const existing = await store.getDocument(ev.entity_id)
    if (ev.deleted) {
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
    if (selectedPaths && !selectedPaths.has(ev.path) && !existing) continue

    const serverText = await client.getBlobText(deviceToken, ev.entity_id, ev.content_hash)
    if (existing?.localDirty && existing.content !== serverText) {
      await store.putConflict({
        entityId: ev.entity_id,
        path: ev.path,
        reason: 'concurrent offline edit conflict',
        localContent: existing.content,
        serverRevision: ev.revision,
        serverHash: ev.content_hash,
        serverContent: serverText,
        createdAt: nowIso(),
      })
      conflicts += 1
      continue
    }

    await store.putDocument({
      entityId: ev.entity_id,
      path: ev.path,
      revision: ev.revision,
      contentHash: ev.content_hash,
      content: serverText,
      pinned: existing?.pinned ?? true,
      localDirty: false,
      updatedAt: ev.recorded_at,
    })
    pulled += 1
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
