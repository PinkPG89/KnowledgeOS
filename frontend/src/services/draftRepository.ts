/**
 * [IndexedDB 브라우저 임시 임시저장소(Draft Repository) 서비스]
 *
 * 마크다운 문서 편집 중 네트워크 차단이나 브라우저 종료 시 데이터 손실을 방지하기 위해
 * IndexedDB 기반으로 임시 작성 본(Draft)을 로컬에 보관 및 복구하는 용도의 서비스입니다.
 */

import type { BrowserDraft } from '@/models/markdown'
import { isMarkdownPath, isRfc3339Milliseconds } from '@/utils/canonicalPath'

const DATABASE_NAME = 'knowledgeos'
const DATABASE_VERSION = 1
const DRAFT_STORE_NAME = 'drafts'
const DRAFT_SCHEMA_VERSION = 1

interface StoredBrowserDraft extends BrowserDraft {
  version: number
}

/** Draft 저장소 인터페이스 */
export interface DraftRepository {
  get(path: string): Promise<BrowserDraft | null>
  put(draft: BrowserDraft): Promise<void>
  remove(path: string): Promise<void>
}

/** IndexedDB 기반 Draft 저장소 구현체 */
export class IndexedDbDraftRepository implements DraftRepository {
  private databasePromise: Promise<IDBDatabase> | null = null

  constructor(
    private readonly factory: IDBFactory,
    private readonly databaseName = DATABASE_NAME,
  ) {}

  /** 지정된 파일 경로의 임시 저장 본 조회 */
  async get(path: string): Promise<BrowserDraft | null> {
    const storedDraft = await this.execute<unknown>('readonly', (store) => store.get(path))
    return parseStoredDraft(storedDraft, path)
  }

  /** 임시 저장 본 추가 또는 업데이트 */
  async put(draft: BrowserDraft): Promise<void> {
    const storedDraft: StoredBrowserDraft = {
      version: DRAFT_SCHEMA_VERSION,
      ...draft,
    }
    await this.execute('readwrite', (store) => store.put(storedDraft))
  }

  /** 임시 저장 본 삭제 */
  async remove(path: string): Promise<void> {
    await this.execute('readwrite', (store) => store.delete(path))
  }

  /** IndexedDB 커넥션 오픈 및 버전 관리 */
  private openDatabase(): Promise<IDBDatabase> {
    if (this.databasePromise) return this.databasePromise

    this.databasePromise = new Promise((resolve, reject) => {
      const request = this.factory.open(this.databaseName, DATABASE_VERSION)

      request.onupgradeneeded = () => {
        const database = request.result
        if (!database.objectStoreNames.contains(DRAFT_STORE_NAME)) {
          database.createObjectStore(DRAFT_STORE_NAME, { keyPath: 'path' })
        }
      }
      request.onsuccess = () => {
        const database = request.result
        database.onversionchange = () => {
          database.close()
          this.databasePromise = null
        }
        resolve(database)
      }
      request.onerror = () => {
        this.databasePromise = null
        reject(request.error ?? new Error('IndexedDB open failed'))
      }
      request.onblocked = () => {
        this.databasePromise = null
        reject(new Error('IndexedDB upgrade was blocked'))
      }
    })

    return this.databasePromise
  }

  /** IndexedDB 트랜잭션 래퍼 함수 */
  private async execute<Result>(
    mode: IDBTransactionMode,
    operation: (store: IDBObjectStore) => IDBRequest<Result>,
  ): Promise<Result> {
    const database = await this.openDatabase()

    return new Promise((resolve, reject) => {
      const transaction = database.transaction(DRAFT_STORE_NAME, mode)
      const request = operation(transaction.objectStore(DRAFT_STORE_NAME))
      let result: Result

      request.onsuccess = () => {
        result = request.result
      }
      transaction.oncomplete = () => resolve(result)
      transaction.onerror = () =>
        reject(transaction.error ?? request.error ?? new Error('IndexedDB transaction failed'))
      transaction.onabort = () =>
        reject(transaction.error ?? request.error ?? new Error('IndexedDB transaction aborted'))
    })
  }
}

const browserDraftRepositories = new Map<string, DraftRepository>()

/** 글로벌 IDBFactory를 활용하여 싱글톤 DraftRepository 인스턴스 반환 */
export function getBrowserDraftRepository(account?: string): DraftRepository | undefined {
  let factory: IDBFactory | undefined
  try {
    factory = globalThis.indexedDB
  } catch {
    return undefined
  }

  if (!factory) return undefined
  const name = account ? `${DATABASE_NAME}:web:${account}` : DATABASE_NAME
  let repository = browserDraftRepositories.get(name)
  if (!repository) {
    repository = new IndexedDbDraftRepository(factory, name)
    browserDraftRepositories.set(name, repository)
  }
  return repository
}

/** IndexedDB에서 꺼낸 데이터를 BrowserDraft 검증 모델로 변환 */
function parseStoredDraft(value: unknown, expectedPath: string): BrowserDraft | null {
  if (
    !isRecord(value) ||
    value.version !== DRAFT_SCHEMA_VERSION ||
    value.path !== expectedPath ||
    !isMarkdownPath(value.path) ||
    !isSha256Hash(value.baseHash) ||
    typeof value.content !== 'string' ||
    typeof value.updatedAt !== 'string' ||
    !isRfc3339Milliseconds(value.updatedAt)
  ) {
    return null
  }

  return {
    path: value.path,
    baseHash: value.baseHash,
    content: value.content,
    updatedAt: value.updatedAt,
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function isSha256Hash(value: unknown): value is string {
  return typeof value === 'string' && /^sha256:[0-9a-f]{64}$/.test(value)
}
