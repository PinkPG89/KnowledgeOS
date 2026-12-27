/**
 * [계정·Origin·Vault 격리형 PWA 오프라인 저장소 (IndexedDB)]
 *
 * 선택한 Markdown 자료, 오프라인 편집 outbox, 충돌 기록, 동기화 cursor/기기 메타데이터를
 * `origin + account + scopeRoot`별 독립 IndexedDB 데이터베이스에 보존한다.
 * - QuotaExceededError 발생 시 기존 저장 자료를 훼손하지 않고 명시적 오류를 반환한다.
 * - 로그아웃 시 계정 스코프의 오프라인 캐시와 기기 토큰을 안전하게 격리·정리한다.
 */

const OFFLINE_DB_PREFIX = 'knowledgeos:offline:v1'
const OFFLINE_DB_VERSION = 1

const STORE_DOCUMENTS = 'documents'
const STORE_OUTBOX = 'outbox'
const STORE_CONFLICTS = 'conflicts'
const STORE_META = 'meta'

export class OfflineStorageQuotaError extends Error {
  constructor(message = '브라우저 오프라인 저장 공간이 부족합니다. 기존 저장 자료는 보존됩니다.') {
    super(message)
    this.name = 'OfflineStorageQuotaError'
  }
}

export interface OfflineDocumentRecord {
  entityId: string
  path: string
  revision: number
  contentHash: string
  content: string
  pinned: boolean
  localDirty: boolean
  updatedAt: string
}

export interface OfflineOutboxRecord {
  operationId: string
  entityId: string
  path: string
  op: 'create' | 'replace'
  baseRevision: number
  baseHash: string | null
  contentUtf8: string
  createdAt: string
}

export interface OfflineConflictRecord {
  entityId: string
  path: string
  reason: string
  localContent: string
  serverRevision: number | null
  serverHash: string | null
  serverContent: string | null
  createdAt: string
}

export interface OfflineSyncMeta {
  key: 'sync'
  syncVaultId: string | null
  logGeneration: string | null
  lastSeq: number
  deviceId: string | null
  deviceToken: string | null
  updatedAt: string
}

export interface LocalSearchHit {
  entityId: string
  path: string
  title: string
  snippet: string
  localDirty: boolean
}

export interface PushReceiptUpdate {
  operationId: string
  entityId: string
  revision: number
  contentHash: string | null
  updatedAt: string
}

export interface OfflineSyncStore {
  readonly namespace: string
  getMeta(): Promise<OfflineSyncMeta | null>
  putMeta(meta: OfflineSyncMeta): Promise<void>
  listDocuments(): Promise<OfflineDocumentRecord[]>
  getDocument(entityId: string): Promise<OfflineDocumentRecord | null>
  putDocument(doc: OfflineDocumentRecord): Promise<void>
  deleteDocument(entityId: string): Promise<void>
  listOutbox(): Promise<OfflineOutboxRecord[]>
  putOutbox(entry: OfflineOutboxRecord): Promise<void>
  deleteOutboxByOperationId(operationId: string): Promise<void>
  deleteOutboxByEntityId(entityId: string): Promise<void>
  /** 본문과 전송 대기열을 단일 트랜잭션으로 원자 저장한다(용량 초과 시 양쪽 롤백). */
  saveDocumentAndOutboxAtomic(doc: OfflineDocumentRecord, entry: OfflineOutboxRecord): Promise<void>
  /** 전송 완료 영수증을 작업 ID 기준으로 반영하며, 전송 중 후속 편집이 있으면 localDirty와 새 outbox를 보존한다. */
  applyPushReceiptAtomic(update: PushReceiptUpdate): Promise<void>
  listConflicts(): Promise<OfflineConflictRecord[]>
  putConflict(conflict: OfflineConflictRecord): Promise<void>
  deleteConflict(entityId: string): Promise<void>
  searchDocuments(query: string): Promise<LocalSearchHit[]>
  clearAll(): Promise<void>
}

export function buildOfflineNamespace(origin: string, account: string, scopeRoot: string): string {
  const safeOrigin = origin.trim() || 'local'
  const safeAccount = account.trim() || 'anonymous'
  const safeRoot = scopeRoot.trim() || 'root'
  return `${OFFLINE_DB_PREFIX}:${safeOrigin}:${safeAccount}:${safeRoot}`
}

export function isQuotaExceededError(error: unknown): boolean {
  if (!error || typeof error !== 'object') return false
  const err = error as { name?: string; code?: number }
  return (
    err.name === 'QuotaExceededError' ||
    err.name === 'NS_ERROR_DOM_QUOTA_REACHED' ||
    err.code === 22 ||
    err.code === 1014
  )
}

export function searchOfflineRecords(
  documents: readonly OfflineDocumentRecord[],
  rawQuery: string,
): LocalSearchHit[] {
  const tokens = rawQuery
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .filter((token) => token.length > 0)
  if (tokens.length === 0) return []

  const hits: LocalSearchHit[] = []
  for (const doc of documents) {
    const title = extractMarkdownTitle(doc.path, doc.content)
    const haystack = `${doc.path}\n${title}\n${doc.content}`.toLowerCase()
    if (!tokens.every((token) => haystack.includes(token))) {
      continue
    }
    hits.push({
      entityId: doc.entityId,
      path: doc.path,
      title,
      snippet: buildSnippet(doc.content, tokens[0] ?? ''),
      localDirty: doc.localDirty,
    })
  }
  hits.sort((a, b) => a.path.localeCompare(b.path))
  return hits
}

function extractMarkdownTitle(path: string, content: string): string {
  for (const line of content.split('\n')) {
    const trimmed = line.trim()
    if (trimmed.startsWith('# ')) {
      const heading = trimmed.slice(2).trim()
      if (heading.length > 0) return heading
    }
  }
  const slash = path.lastIndexOf('/')
  const name = slash >= 0 ? path.slice(slash + 1) : path
  return name.endsWith('.md') ? name.slice(0, -3) : name
}

function buildSnippet(content: string, token: string): string {
  const flat = content.replace(/\s+/g, ' ').trim()
  if (flat.length === 0) return ''
  const idx = flat.toLowerCase().indexOf(token)
  if (idx < 0) return flat.slice(0, 120)
  const start = Math.max(0, idx - 32)
  const end = Math.min(flat.length, idx + token.length + 72)
  const prefix = start > 0 ? '…' : ''
  const suffix = end < flat.length ? '…' : ''
  return `${prefix}${flat.slice(start, end)}${suffix}`
}

export class IndexedDbOfflineSyncStore implements OfflineSyncStore {
  readonly namespace: string
  private databasePromise: Promise<IDBDatabase> | null = null

  constructor(
    private readonly factory: IDBFactory,
    namespace: string,
  ) {
    this.namespace = namespace
  }

  async getMeta(): Promise<OfflineSyncMeta | null> {
    const result = await this.execute<OfflineSyncMeta | undefined>(STORE_META, 'readonly', (s) =>
      s.get('sync'),
    )
    return result ?? null
  }

  async putMeta(meta: OfflineSyncMeta): Promise<void> {
    // 브라우저 IndexedDB에는 장기 deviceToken을 평문 보관하지 않습니다.
    const sanitized: OfflineSyncMeta = { ...meta, deviceToken: null }
    await this.execute(STORE_META, 'readwrite', (s) => s.put(sanitized))
  }

  async listDocuments(): Promise<OfflineDocumentRecord[]> {
    const items = await this.execute<OfflineDocumentRecord[]>(STORE_DOCUMENTS, 'readonly', (s) =>
      s.getAll(),
    )
    return [...items].sort((a, b) => a.path.localeCompare(b.path))
  }

  async getDocument(entityId: string): Promise<OfflineDocumentRecord | null> {
    const result = await this.execute<OfflineDocumentRecord | undefined>(
      STORE_DOCUMENTS,
      'readonly',
      (s) => s.get(entityId),
    )
    return result ?? null
  }

  async putDocument(doc: OfflineDocumentRecord): Promise<void> {
    await this.execute(STORE_DOCUMENTS, 'readwrite', (s) => s.put(doc))
  }

  async deleteDocument(entityId: string): Promise<void> {
    await this.execute(STORE_DOCUMENTS, 'readwrite', (s) => s.delete(entityId))
  }

  async listOutbox(): Promise<OfflineOutboxRecord[]> {
    const items = await this.execute<OfflineOutboxRecord[]>(STORE_OUTBOX, 'readonly', (s) =>
      s.getAll(),
    )
    return [...items].sort((a, b) => a.createdAt.localeCompare(b.createdAt))
  }

  async putOutbox(entry: OfflineOutboxRecord): Promise<void> {
    await this.execute(STORE_OUTBOX, 'readwrite', (s) => s.put(entry))
  }

  async deleteOutboxByOperationId(operationId: string): Promise<void> {
    await this.execute(STORE_OUTBOX, 'readwrite', (s) => s.delete(operationId))
  }

  async deleteOutboxByEntityId(entityId: string): Promise<void> {
    const entries = await this.listOutbox()
    for (const entry of entries) {
      if (entry.entityId === entityId) {
        await this.deleteOutboxByOperationId(entry.operationId)
      }
    }
  }

  async saveDocumentAndOutboxAtomic(
    doc: OfflineDocumentRecord,
    entry: OfflineOutboxRecord,
  ): Promise<void> {
    const db = await this.openDatabase()
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction([STORE_DOCUMENTS, STORE_OUTBOX], 'readwrite')
      const docStore = tx.objectStore(STORE_DOCUMENTS)
      const outboxStore = tx.objectStore(STORE_OUTBOX)
      const existingReq = outboxStore.getAll() as IDBRequest<OfflineOutboxRecord[]>
      existingReq.onsuccess = () => {
        for (const item of existingReq.result ?? []) {
          if (item.entityId === doc.entityId) {
            outboxStore.delete(item.operationId)
          }
        }
        docStore.put(doc)
        outboxStore.put(entry)
      }
      tx.oncomplete = () => resolve()
      const fail = () => {
        const err = tx.error ?? existingReq.error ?? new Error('IndexedDB atomic edit failed')
        reject(isQuotaExceededError(err) ? new OfflineStorageQuotaError() : err)
      }
      tx.onerror = fail
      tx.onabort = fail
    })
  }

  async applyPushReceiptAtomic(update: PushReceiptUpdate): Promise<void> {
    const db = await this.openDatabase()
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction([STORE_DOCUMENTS, STORE_OUTBOX], 'readwrite')
      const docStore = tx.objectStore(STORE_DOCUMENTS)
      const outboxStore = tx.objectStore(STORE_OUTBOX)

      outboxStore.delete(update.operationId)
      const allOutboxReq = outboxStore.getAll() as IDBRequest<OfflineOutboxRecord[]>
      const docReq = docStore.get(update.entityId) as IDBRequest<OfflineDocumentRecord | undefined>

      let outboxItems: OfflineOutboxRecord[] | null = null
      let docItem: OfflineDocumentRecord | undefined
      let docLoaded = false

      const tryFinalize = () => {
        if (outboxItems === null || !docLoaded) return
        const remainingForEntity = outboxItems.filter(
          (item) => item.entityId === update.entityId && item.operationId !== update.operationId,
        )
        const nextHash = update.contentHash ?? docItem?.contentHash ?? ''
        for (const pending of remainingForEntity) {
          outboxStore.put({
            ...pending,
            op: 'replace',
            baseRevision: update.revision,
            baseHash: nextHash,
          })
        }
        if (docItem) {
          docStore.put({
            ...docItem,
            revision: update.revision,
            contentHash: nextHash,
            localDirty: remainingForEntity.length > 0,
            updatedAt: update.updatedAt,
          })
        }
      }

      allOutboxReq.onsuccess = () => {
        outboxItems = allOutboxReq.result ?? []
        tryFinalize()
      }
      docReq.onsuccess = () => {
        docItem = docReq.result
        docLoaded = true
        tryFinalize()
      }

      tx.oncomplete = () => resolve()
      const fail = () => {
        const err = tx.error ?? new Error('IndexedDB receipt update failed')
        reject(isQuotaExceededError(err) ? new OfflineStorageQuotaError() : err)
      }
      tx.onerror = fail
      tx.onabort = fail
    })
  }

  async listConflicts(): Promise<OfflineConflictRecord[]> {
    const items = await this.execute<OfflineConflictRecord[]>(STORE_CONFLICTS, 'readonly', (s) =>
      s.getAll(),
    )
    return [...items].sort((a, b) => a.createdAt.localeCompare(b.createdAt))
  }

  async putConflict(conflict: OfflineConflictRecord): Promise<void> {
    await this.execute(STORE_CONFLICTS, 'readwrite', (s) => s.put(conflict))
  }

  async deleteConflict(entityId: string): Promise<void> {
    await this.execute(STORE_CONFLICTS, 'readwrite', (s) => s.delete(entityId))
  }

  async searchDocuments(query: string): Promise<LocalSearchHit[]> {
    const docs = await this.listDocuments()
    return searchOfflineRecords(docs, query)
  }

  async clearAll(): Promise<void> {
    const db = await this.openDatabase()
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(
        [STORE_DOCUMENTS, STORE_OUTBOX, STORE_CONFLICTS, STORE_META],
        'readwrite',
      )
      tx.objectStore(STORE_DOCUMENTS).clear()
      tx.objectStore(STORE_OUTBOX).clear()
      tx.objectStore(STORE_CONFLICTS).clear()
      tx.objectStore(STORE_META).clear()
      tx.oncomplete = () => resolve()
      tx.onerror = () => reject(tx.error ?? new Error('IndexedDB clear failed'))
      tx.onabort = () => reject(tx.error ?? new Error('IndexedDB clear aborted'))
    })
  }

  private openDatabase(): Promise<IDBDatabase> {
    if (this.databasePromise) return this.databasePromise
    this.databasePromise = new Promise((resolve, reject) => {
      const req = this.factory.open(this.namespace, OFFLINE_DB_VERSION)
      req.onupgradeneeded = () => {
        const db = req.result
        if (!db.objectStoreNames.contains(STORE_DOCUMENTS)) {
          db.createObjectStore(STORE_DOCUMENTS, { keyPath: 'entityId' })
        }
        if (!db.objectStoreNames.contains(STORE_OUTBOX)) {
          db.createObjectStore(STORE_OUTBOX, { keyPath: 'operationId' })
        }
        if (!db.objectStoreNames.contains(STORE_CONFLICTS)) {
          db.createObjectStore(STORE_CONFLICTS, { keyPath: 'entityId' })
        }
        if (!db.objectStoreNames.contains(STORE_META)) {
          db.createObjectStore(STORE_META, { keyPath: 'key' })
        }
      }
      req.onsuccess = () => {
        const db = req.result
        db.onversionchange = () => {
          db.close()
          this.databasePromise = null
        }
        resolve(db)
      }
      req.onerror = () => {
        this.databasePromise = null
        const err = req.error ?? new Error('IndexedDB open failed')
        reject(isQuotaExceededError(err) ? new OfflineStorageQuotaError() : err)
      }
      req.onblocked = () => {
        this.databasePromise = null
        reject(new Error('IndexedDB upgrade was blocked'))
      }
    })
    return this.databasePromise
  }

  private async execute<Result>(
    storeName: string,
    mode: IDBTransactionMode,
    op: (store: IDBObjectStore) => IDBRequest<Result>,
  ): Promise<Result> {
    const db = await this.openDatabase()
    return new Promise((resolve, reject) => {
      const tx = db.transaction(storeName, mode)
      const req = op(tx.objectStore(storeName))
      let value: Result
      req.onsuccess = () => {
        value = req.result
      }
      tx.oncomplete = () => resolve(value)
      const fail = () => {
        const err = tx.error ?? req.error ?? new Error('IndexedDB operation failed')
        reject(isQuotaExceededError(err) ? new OfflineStorageQuotaError() : err)
      }
      tx.onerror = fail
      tx.onabort = fail
    })
  }
}

/** 테스트 및 IndexedDB 미지원 환경을 위한 격리형 메모리 저장소 */
export class InMemoryOfflineSyncStore implements OfflineSyncStore {
  readonly namespace: string
  private meta: OfflineSyncMeta | null = null
  private readonly docs = new Map<string, OfflineDocumentRecord>()
  private readonly outbox = new Map<string, OfflineOutboxRecord>()
  private readonly conflicts = new Map<string, OfflineConflictRecord>()
  private quotaLimitBytes: number | null

  constructor(namespace: string, quotaLimitBytes: number | null = null) {
    this.namespace = namespace
    this.quotaLimitBytes = quotaLimitBytes
  }

  setQuotaLimitBytes(limit: number | null) {
    this.quotaLimitBytes = limit
  }

  private usedBytes(): number {
    const encoder = new TextEncoder()
    let total = 0
    for (const doc of this.docs.values()) {
      total += encoder.encode(doc.content).byteLength
    }
    for (const entry of this.outbox.values()) {
      total += encoder.encode(entry.contentUtf8).byteLength
    }
    return total
  }

  private assertQuota(deltaBytes: number) {
    if (this.quotaLimitBytes === null) return
    if (this.usedBytes() + deltaBytes > this.quotaLimitBytes) {
      throw new OfflineStorageQuotaError()
    }
  }

  async getMeta(): Promise<OfflineSyncMeta | null> {
    return this.meta ? { ...this.meta } : null
  }

  async putMeta(meta: OfflineSyncMeta): Promise<void> {
    this.meta = { ...meta, deviceToken: null }
  }

  async listDocuments(): Promise<OfflineDocumentRecord[]> {
    return [...this.docs.values()]
      .map((d) => ({ ...d }))
      .sort((a, b) => a.path.localeCompare(b.path))
  }

  async getDocument(entityId: string): Promise<OfflineDocumentRecord | null> {
    const doc = this.docs.get(entityId)
    return doc ? { ...doc } : null
  }

  async putDocument(doc: OfflineDocumentRecord): Promise<void> {
    const prevSize = this.docs.has(doc.entityId)
      ? new TextEncoder().encode(this.docs.get(doc.entityId)?.content ?? '').byteLength
      : 0
    const nextSize = new TextEncoder().encode(doc.content).byteLength
    this.assertQuota(Math.max(0, nextSize - prevSize))
    this.docs.set(doc.entityId, { ...doc })
  }

  async deleteDocument(entityId: string): Promise<void> {
    this.docs.delete(entityId)
  }

  async listOutbox(): Promise<OfflineOutboxRecord[]> {
    return [...this.outbox.values()]
      .map((o) => ({ ...o }))
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt))
  }

  async putOutbox(entry: OfflineOutboxRecord): Promise<void> {
    this.assertQuota(new TextEncoder().encode(entry.contentUtf8).byteLength)
    this.outbox.set(entry.operationId, { ...entry })
  }

  async deleteOutboxByOperationId(operationId: string): Promise<void> {
    this.outbox.delete(operationId)
  }

  async deleteOutboxByEntityId(entityId: string): Promise<void> {
    for (const [opId, entry] of this.outbox.entries()) {
      if (entry.entityId === entityId) {
        this.outbox.delete(opId)
      }
    }
  }

  async saveDocumentAndOutboxAtomic(
    doc: OfflineDocumentRecord,
    entry: OfflineOutboxRecord,
  ): Promise<void> {
    const encoder = new TextEncoder()
    const prevDocBytes = this.docs.has(doc.entityId)
      ? encoder.encode(this.docs.get(doc.entityId)?.content ?? '').byteLength
      : 0
    let prevOutboxBytes = 0
    for (const existing of this.outbox.values()) {
      if (existing.entityId === doc.entityId) {
        prevOutboxBytes += encoder.encode(existing.contentUtf8).byteLength
      }
    }
    const nextDocBytes = encoder.encode(doc.content).byteLength
    const nextOutboxBytes = encoder.encode(entry.contentUtf8).byteLength
    const delta = nextDocBytes + nextOutboxBytes - (prevDocBytes + prevOutboxBytes)
    // 용량 검사에 실패하면 기존 문서와 기존 대기열을 전혀 건드리지 않고 원자적으로 롤백한다.
    this.assertQuota(delta)

    for (const [opId, existing] of this.outbox.entries()) {
      if (existing.entityId === doc.entityId) {
        this.outbox.delete(opId)
      }
    }
    this.docs.set(doc.entityId, { ...doc })
    this.outbox.set(entry.operationId, { ...entry })
  }

  async applyPushReceiptAtomic(update: PushReceiptUpdate): Promise<void> {
    this.outbox.delete(update.operationId)
    const doc = this.docs.get(update.entityId)
    const nextHash = update.contentHash ?? doc?.contentHash ?? ''

    let hasRemainingForEntity = false
    for (const [opId, pending] of this.outbox.entries()) {
      if (pending.entityId === update.entityId) {
        hasRemainingForEntity = true
        this.outbox.set(opId, {
          ...pending,
          op: 'replace',
          baseRevision: update.revision,
          baseHash: nextHash,
        })
      }
    }

    if (doc) {
      this.docs.set(update.entityId, {
        ...doc,
        revision: update.revision,
        contentHash: nextHash,
        localDirty: hasRemainingForEntity,
        updatedAt: update.updatedAt,
      })
    }
  }

  async listConflicts(): Promise<OfflineConflictRecord[]> {
    return [...this.conflicts.values()]
      .map((c) => ({ ...c }))
      .sort((a, b) => a.createdAt.localeCompare(b.createdAt))
  }

  async putConflict(conflict: OfflineConflictRecord): Promise<void> {
    this.conflicts.set(conflict.entityId, { ...conflict })
  }

  async deleteConflict(entityId: string): Promise<void> {
    this.conflicts.delete(entityId)
  }

  async searchDocuments(query: string): Promise<LocalSearchHit[]> {
    return searchOfflineRecords([...this.docs.values()], query)
  }

  async clearAll(): Promise<void> {
    this.meta = null
    this.docs.clear()
    this.outbox.clear()
    this.conflicts.clear()
  }
}

const browserOfflineStores = new Map<string, OfflineSyncStore>()

export function getBrowserOfflineSyncStore(
  account: string,
  scopeRoot: string,
): OfflineSyncStore | undefined {
  const origin = typeof window !== 'undefined' ? window.location.origin : 'local'
  const namespace = buildOfflineNamespace(origin, account, scopeRoot)
  const existing = browserOfflineStores.get(namespace)
  if (existing) return existing

  let factory: IDBFactory | undefined
  try {
    factory = globalThis.indexedDB
  } catch {
    return undefined
  }
  if (!factory) return undefined
  const store = new IndexedDbOfflineSyncStore(factory, namespace)
  browserOfflineStores.set(namespace, store)
  return store
}

export async function purgeBrowserOfflineSyncStore(
  account: string,
  scopeRoot: string,
): Promise<void> {
  const origin = typeof window !== 'undefined' ? window.location.origin : 'local'
  const namespace = buildOfflineNamespace(origin, account, scopeRoot)
  const store =
    browserOfflineStores.get(namespace) ?? getBrowserOfflineSyncStore(account, scopeRoot)
  if (store) {
    await store.clearAll()
  }
  browserOfflineStores.delete(namespace)
}
