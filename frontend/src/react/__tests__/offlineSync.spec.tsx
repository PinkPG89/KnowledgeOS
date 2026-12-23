import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

import OfflineSyncPanel from '../offline/OfflineSyncPanel'
import {
  buildOfflineNamespace,
  InMemoryOfflineSyncStore,
  OfflineStorageQuotaError,
} from '@/services/offlineSyncStore'
import {
  HttpSyncApiClient,
  resolveOfflineConflict,
  runPwaSyncCycle,
  saveOfflineDocumentEdit,
  type SyncApiClient,
} from '@/services/syncClient'

const HASH_V1 = 'sha256:1111111111111111111111111111111111111111111111111111111111111111'
const HASH_V2 = 'sha256:2222222222222222222222222222222222222222222222222222222222222222'
const HASH_V3 = 'sha256:3333333333333333333333333333333333333333333333333333333333333333'

describe('PWA 오프라인 저장소 격리·용량 초과·공통 동기화', () => {
  let container: HTMLDivElement | null = null
  let root: Root | null = null

  afterEach(async () => {
    if (root) {
      await act(async () => root?.unmount())
      root = null
    }
    container?.remove()
    container = null
    vi.restoreAllMocks()
  })

  it('계정·Origin·Vault별 네임스페이스를 격리하고 로그아웃 시 저장 자료를 완전히 비운다', async () => {
    const nsA = buildOfflineNamespace('https://vault.example', 'editor-a', 'team-a')
    const nsB = buildOfflineNamespace('https://vault.example', 'editor-b', 'team-b')
    expect(nsA).not.toBe(nsB)

    const storeA = new InMemoryOfflineSyncStore(nsA)
    const storeB = new InMemoryOfflineSyncStore(nsB)

    await storeA.putDocument({
      entityId: '01985000-0000-7000-8000-000000000101',
      path: 'team-a/비밀노트.md',
      revision: 1,
      contentHash: HASH_V1,
      content: '# 팀 A 오프라인 노트\n핵심키워드',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-20T00:00:00.000Z',
    })

    expect(await storeB.listDocuments()).toHaveLength(0)
    expect(await storeA.searchDocuments('핵심키워드')).toHaveLength(1)

    await storeA.clearAll()
    expect(await storeA.listDocuments()).toHaveLength(0)
    expect(await storeA.getMeta()).toBeNull()
  })

  it('저장 공간 부족(QuotaExceededError) 시 기존 보관 문서와 outbox를 훼손하지 않는다', async () => {
    const store = new InMemoryOfflineSyncStore('test:quota', 120)
    await store.putDocument({
      entityId: '01985000-0000-7000-8000-000000000102',
      path: 'notes/keep.md',
      revision: 1,
      contentHash: HASH_V1,
      content: '# 보존 문서',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-20T00:00:00.000Z',
    })

    await expect(
      store.putDocument({
        entityId: '01985000-0000-7000-8000-000000000103',
        path: 'notes/huge.md',
        revision: 1,
        contentHash: HASH_V2,
        content: '가'.repeat(200),
        pinned: true,
        localDirty: false,
        updatedAt: '2026-12-20T00:00:00.000Z',
      }),
    ).rejects.toThrow(OfflineStorageQuotaError)

    const remaining = await store.listDocuments()
    expect(remaining).toHaveLength(1)
    expect(remaining[0]?.path).toBe('notes/keep.md')
  })

  it('선택 보관·오프라인 편집·충돌 보존·해결·resnapshot_required 복구까지 /api/sync/v1 계약을 수행한다', async () => {
    const store = new InMemoryOfflineSyncStore('test:sync')
    const entityA = '01985000-0000-7000-8000-000000000201'
    const entityB = '01985000-0000-7000-8000-000000000202'

    let changesMode: 'normal' | 'resnapshot' = 'normal'
    const client: SyncApiClient = {
      registerDevice: vi.fn().mockResolvedValue({
        sync_vault_id: '01985000-0000-7000-8000-000000000001',
        log_generation: '01985000-0000-7000-8000-000000000010',
        device_id: '01985000-0000-7000-8000-000000000020',
        device_token: 'a'.repeat(64),
        account_id: 'editor',
        device_name: 'KnowledgeOS-PWA',
      }),
      revokeDevice: vi.fn().mockResolvedValue(undefined),
      getSnapshot: vi.fn().mockImplementation(async () => ({
        sync_vault_id: '01985000-0000-7000-8000-000000000001',
        log_generation:
          changesMode === 'resnapshot'
            ? '01985000-0000-7000-8000-000000000099'
            : '01985000-0000-7000-8000-000000000010',
        snapshot_cursor: 5,
        entities: [
          {
            entity_id: entityA,
            kind: 'markdown',
            path: 'team/회의.md',
            revision: changesMode === 'resnapshot' ? 2 : 1,
            content_hash: changesMode === 'resnapshot' ? HASH_V2 : HASH_V1,
            size_bytes: 32,
            deleted: false,
            updated_at: '2026-12-20T00:00:00.000Z',
          },
          {
            entity_id: entityB,
            kind: 'markdown',
            path: 'team/미선택.md',
            revision: 1,
            content_hash: HASH_V2,
            size_bytes: 32,
            deleted: false,
            updated_at: '2026-12-20T00:00:00.000Z',
          },
        ],
      })),
      getChanges: vi.fn().mockImplementation(async () => {
        if (changesMode === 'resnapshot') {
          return {
            kind: 'resnapshot_required',
            currentGeneration: '01985000-0000-7000-8000-000000000099',
          }
        }
        return {
          kind: 'ok',
          page: {
            sync_vault_id: '01985000-0000-7000-8000-000000000001',
            log_generation: '01985000-0000-7000-8000-000000000010',
            next_cursor: 6,
            has_more: false,
            events: [
              {
                seq: 6,
                entity_id: entityA,
                kind: 'markdown',
                path: 'team/회의.md',
                revision: 2,
                content_hash: HASH_V2,
                size_bytes: 40,
                deleted: false,
                recorded_at: '2026-12-20T00:01:00.000Z',
              },
            ],
          },
        }
      }),
      submitOperation: vi.fn().mockResolvedValue({
        kind: 'ok',
        receipt: {
          operation_id: '01985000-0000-7000-8000-000000000301',
          entity_id: entityA,
          kind: 'markdown',
          revision: 3,
          path: 'team/회의.md',
          content_hash: HASH_V3,
          deleted: false,
          change_seq: 7,
          replayed: false,
        },
      }),
      getBlobText: vi.fn().mockImplementation(async (_token, _eid, blobId) => {
        if (blobId === HASH_V1) return '# 회의\n초기 본문'
        if (blobId === HASH_V2) return '# 회의\n서버 동시 수정본'
        return '# 회의\n로컬 유지본'
      }),
    }

    // 1. 선택 경로만 오프라인 보관 (장기 deviceToken은 IndexedDB에 평문 저장하지 않음)
    const initial = await runPwaSyncCycle({
      store,
      client,
      selectedPaths: new Set(['team/회의.md']),
    })
    expect(initial.pulled).toBe(1)
    expect((await store.listDocuments()).map((d) => d.path)).toEqual(['team/회의.md'])
    const storedMeta = await store.getMeta()
    expect(storedMeta?.deviceId).toBe('01985000-0000-7000-8000-000000000020')
    expect(storedMeta?.deviceToken).toBeNull()

    // HttpSyncApiClient는 deviceId 전달 시 Bearer 대신 X-KnowledgeOS-Device-Id + same-origin 쿠키를 사용한다.
    const fetchMock = vi.fn().mockResolvedValue(
      new Response(
        JSON.stringify({
          sync_vault_id: '01985000-0000-7000-8000-000000000001',
          log_generation: '01985000-0000-7000-8000-000000000010',
          snapshot_cursor: 1,
          entities: [],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    )
    const httpClient = new HttpSyncApiClient(fetchMock as unknown as typeof fetch)
    await httpClient.getSnapshot('01985000-0000-7000-8000-000000000020')
    const [, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(init.credentials).toBe('same-origin')
    expect(init.headers).toEqual({
      'X-KnowledgeOS-Device-Id': '01985000-0000-7000-8000-000000000020',
    })

    // 2. 오프라인 상태에서 로컬 편집 및 한글 검색
    await saveOfflineDocumentEdit(store, entityA, '# 회의\n오프라인 한글 편집')
    expect((await store.searchDocuments('오프라인 한글')).map((h) => h.path)).toEqual([
      'team/회의.md',
    ])

    // 3. 재연결 시 서버 변경과 동시 편집 충돌 발생 -> 로컬 편집 덮어쓰지 않고 충돌 보존
    const conflicted = await runPwaSyncCycle({ store, client })
    expect(conflicted.conflicts).toBe(1)
    expect((await store.getDocument(entityA))?.content).toBe('# 회의\n오프라인 한글 편집')
    const conflictList = await store.listConflicts()
    expect(conflictList).toHaveLength(1)
    expect(conflictList[0]?.serverContent).toBe('# 회의\n서버 동시 수정본')

    // 4. 사용자가 로컬 유지(keep_local) 선택 후 재동기화 -> 서버 rev 3으로 수렴
    await resolveOfflineConflict(store, entityA, 'keep_local')
    changesMode = 'resnapshot'
    const recovered = await runPwaSyncCycle({ store, client })
    expect(recovered.resnapshotted).toBe(true)
    expect(recovered.pushed).toBe(1)
    expect(await store.listConflicts()).toHaveLength(0)
    expect((await store.getDocument(entityA))?.revision).toBe(3)
  })

  it('OfflineSyncPanel에서 동기화·로컬 검색·오프라인 편집·충돌 해결 UI가 동작한다', async () => {
    const store = new InMemoryOfflineSyncStore('test:panel')
    const entityId = '01985000-0000-7000-8000-000000000401'
    await store.putDocument({
      entityId,
      path: 'projects/plan.md',
      revision: 1,
      contentHash: HASH_V1,
      content: '# 프로젝트 계획\n오프라인테스트토큰',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-20T00:00:00.000Z',
    })
    await store.putConflict({
      entityId,
      path: 'projects/plan.md',
      reason: 'concurrent offline edit conflict',
      localContent: '# 로컬 본문',
      serverRevision: 2,
      serverHash: HASH_V2,
      serverContent: '# 서버 최신 본문',
      createdAt: '2026-12-20T00:01:00.000Z',
    })

    const onOpen = vi.fn()
    container = document.createElement('div')
    document.body.appendChild(container)
    root = createRoot(container)

    await act(async () => {
      root?.render(
        <OfflineSyncPanel
          store={store}
          canEdit={true}
          online={false}
          activePath="projects/plan.md"
          onOpen={onOpen}
        />,
      )
    })

    expect(container.textContent).toContain('projects/plan.md')
    expect(container.textContent).toContain('충돌 해결 필요 (1)')

    // 오프라인 상태에서도 로컬 검색이 동작
    const searchInput = container.querySelector('input[type="search"]') as HTMLInputElement
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
      setter?.call(searchInput, '오프라인테스트토큰')
      searchInput.dispatchEvent(new Event('input', { bubbles: true }))
    })
    await act(async () => {
      await Promise.resolve()
    })
    expect(container.textContent).toContain('프로젝트 계획')

    // 충돌 해결("서버 버전 적용") 클릭 시 서버 본문으로 교체되고 충돌 목록 해소
    const acceptButton = [...container.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('서버 버전 적용'),
    )
    expect(acceptButton).toBeTruthy()
    await act(async () => {
      acceptButton?.click()
    })
    expect((await store.listConflicts()).length).toBe(0)
    expect((await store.getDocument(entityId))?.content).toBe('# 서버 최신 본문')
  })
})
