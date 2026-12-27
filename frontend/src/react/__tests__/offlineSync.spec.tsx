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
      getChanges: vi.fn().mockImplementation(async (_token, cursor, logGeneration) => {
        if (changesMode === 'resnapshot') {
          if (logGeneration !== '01985000-0000-7000-8000-000000000099') {
            return {
              kind: 'resnapshot_required',
              currentGeneration: '01985000-0000-7000-8000-000000000099',
            }
          }
          return {
            kind: 'ok',
            page: {
              sync_vault_id: '01985000-0000-7000-8000-000000000001',
              log_generation: '01985000-0000-7000-8000-000000000099',
              next_cursor: Math.max(cursor, 7),
              has_more: false,
              events: [],
            },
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

  it('다중 페이지 스냅샷(next_after_entity_id) 끝까지 수신·중간 실패 후 재개·재스냅샷 삭제 캐시 정리 및 미전송 편집 격리를 수행한다', async () => {
    const store = new InMemoryOfflineSyncStore('test:paginated-snapshot')
    const e1 = '01985000-0000-7000-8000-000000001001'
    const e2 = '01985000-0000-7000-8000-000000001002'
    const eDeletedClean = '01985000-0000-7000-8000-000000001098'
    const eDeletedDirty = '01985000-0000-7000-8000-000000001099'

    let failSecondPage = true
    const client: SyncApiClient = {
      registerDevice: vi.fn().mockResolvedValue({
        sync_vault_id: '01985000-0000-7000-8000-000000000001',
        log_generation: '01985000-0000-7000-8000-000000000010',
        device_id: '01985000-0000-7000-8000-000000000021',
        device_token: 'b'.repeat(64),
        account_id: 'editor',
        device_name: 'KnowledgeOS-PWA',
      }),
      revokeDevice: vi.fn().mockResolvedValue(undefined),
      getSnapshot: vi.fn().mockImplementation(async (_token: string, after?: string) => {
        if (!after) {
          return {
            sync_vault_id: '01985000-0000-7000-8000-000000000001',
            log_generation: '01985000-0000-7000-8000-000000000010',
            snapshot_cursor: 10,
            entities: [
              {
                entity_id: e1,
                kind: 'markdown',
                path: 'team/page1.md',
                revision: 1,
                content_hash: HASH_V1,
                size_bytes: 16,
                deleted: false,
                updated_at: '2026-12-27T00:00:00.000Z',
              },
            ],
            next_after_entity_id: e1,
          }
        }
        if (failSecondPage) {
          throw new Error('simulated network drop on page 2')
        }
        return {
          sync_vault_id: '01985000-0000-7000-8000-000000000001',
          log_generation: '01985000-0000-7000-8000-000000000010',
          snapshot_cursor: 12,
          entities: [
            {
              entity_id: e2,
              kind: 'markdown',
              path: 'team/page2-selected.md',
              revision: 1,
              content_hash: HASH_V2,
              size_bytes: 16,
              deleted: false,
              updated_at: '2026-12-27T00:00:01.000Z',
            },
          ],
        }
      }),
      getChanges: vi.fn().mockImplementation(async (_token, cursor) => ({
        kind: 'ok' as const,
        page: {
          sync_vault_id: '01985000-0000-7000-8000-000000000001',
          log_generation: '01985000-0000-7000-8000-000000000010',
          next_cursor: cursor,
          has_more: false,
          events: [],
        },
      })),
      submitOperation: vi.fn(),
      getBlobText: vi.fn().mockImplementation(async (_token, _eid, hash) => {
        return hash === HASH_V1 ? '# Page 1' : '# Page 2 Selected'
      }),
    }

    // 1. 2페이지에서 실패하면 logGeneration/커서가 확정되지 않아야 함
    await expect(
      runPwaSyncCycle({ store, client, selectedPaths: new Set(['team/page2-selected.md']) }),
    ).rejects.toThrow('simulated network drop')
    expect((await store.getMeta())?.logGeneration).toBeNull()

    // 기존 캐시에 clean 삭제 항목과 dirty 미전송 항목을 배치한 뒤 재개
    await store.putDocument({
      entityId: eDeletedClean,
      path: 'team/deleted-clean.md',
      revision: 1,
      contentHash: HASH_V1,
      content: 'stale clean',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-26T00:00:00.000Z',
    })
    await store.putDocument({
      entityId: eDeletedDirty,
      path: 'team/deleted-dirty.md',
      revision: 1,
      contentHash: HASH_V1,
      content: 'unsent local edit',
      pinned: true,
      localDirty: true,
      updatedAt: '2026-12-26T00:00:00.000Z',
    })

    // 2. 재개 시 마지막 페이지의 선택 노트를 정상 수신하고, 첫 페이지 커서(10)로 확정한 뒤
    //    서버에서 사라진 clean 캐시는 정리하고 dirty 미전송 편집은 충돌로 격리해야 함
    failSecondPage = false
    const res = await runPwaSyncCycle({
      store,
      client,
      selectedPaths: new Set(['team/page2-selected.md']),
    })
    expect(res.lastSeq).toBe(10)
    expect((await store.getDocument(e2))?.content).toBe('# Page 2 Selected')
    expect(await store.getDocument(eDeletedClean)).toBeNull()
    expect((await store.getDocument(eDeletedDirty))?.content).toBe('unsent local edit')
    expect((await store.listConflicts()).map((c) => c.entityId)).toContain(eDeletedDirty)
  })

  it('전송 영수증 change_seq로 커서를 앞당기지 않고 다른 기기의 중간 변경(seq=2)과 has_more 다중 페이지를 모두 수신한다', async () => {
    const store = new InMemoryOfflineSyncStore('test:other-device-seq')
    const entityLocal = '01985000-0000-7000-8000-000000002001'
    const entityOther = '01985000-0000-7000-8000-000000002002'
    const entityPage2 = '01985000-0000-7000-8000-000000002003'

    await store.putMeta({
      key: 'sync',
      syncVaultId: '01985000-0000-7000-8000-000000000001',
      logGeneration: '01985000-0000-7000-8000-000000000010',
      lastSeq: 1,
      deviceId: '01985000-0000-7000-8000-000000000022',
      deviceToken: null,
      updatedAt: '2026-12-27T00:00:00.000Z',
    })
    await store.putDocument({
      entityId: entityLocal,
      path: 'team/local.md',
      revision: 1,
      contentHash: HASH_V1,
      content: 'v1',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-27T00:00:00.000Z',
    })
    await saveOfflineDocumentEdit(store, entityLocal, 'v2 from pwa')

    let pushedOnServer = false
    const client: SyncApiClient = {
      registerDevice: vi.fn(),
      revokeDevice: vi.fn(),
      getSnapshot: vi.fn(),
      getChanges: vi.fn().mockImplementation(async (_token, cursor) => {
        if (!pushedOnServer) {
          return {
            kind: 'ok' as const,
            page: {
              sync_vault_id: '01985000-0000-7000-8000-000000000001',
              log_generation: '01985000-0000-7000-8000-000000000010',
              next_cursor: 1,
              has_more: false,
              events: [],
            },
          }
        }
        // push 직전 다른 기기가 seq=2를 기록했고, pwa의 push 영수증은 seq=3, 이어서 has_more 페이지에 seq=4가 존재
        if (cursor === 1) {
          return {
            kind: 'ok' as const,
            page: {
              sync_vault_id: '01985000-0000-7000-8000-000000000001',
              log_generation: '01985000-0000-7000-8000-000000000010',
              next_cursor: 3,
              has_more: true,
              events: [
                {
                  seq: 2,
                  entity_id: entityOther,
                  kind: 'markdown',
                  path: 'team/other-device.md',
                  revision: 1,
                  content_hash: HASH_V2,
                  size_bytes: 20,
                  deleted: false,
                  recorded_at: '2026-12-27T00:01:00.000Z',
                },
              ],
            },
          }
        }
        return {
          kind: 'ok' as const,
          page: {
            sync_vault_id: '01985000-0000-7000-8000-000000000001',
            log_generation: '01985000-0000-7000-8000-000000000010',
            next_cursor: 4,
            has_more: false,
            events: [
              {
                seq: 4,
                entity_id: entityPage2,
                kind: 'markdown',
                path: 'team/page2-delta.md',
                revision: 1,
                content_hash: HASH_V3,
                size_bytes: 20,
                deleted: false,
                recorded_at: '2026-12-27T00:02:00.000Z',
              },
            ],
          },
        }
      }),
      submitOperation: vi.fn().mockImplementation(async (_token, opId) => {
        pushedOnServer = true
        return {
          kind: 'ok' as const,
          receipt: {
            operation_id: opId,
            entity_id: entityLocal,
            kind: 'markdown',
            revision: 2,
            path: 'team/local.md',
            content_hash: HASH_V2,
            deleted: false,
            change_seq: 3,
            replayed: false,
          },
        }
      }),
      getBlobText: vi.fn().mockImplementation(async (_token, eid) => {
        if (eid === entityOther) return '# Other Device seq 2'
        if (eid === entityPage2) return '# Page 2 Delta seq 4'
        return 'v2 from pwa'
      }),
    }

    const res = await runPwaSyncCycle({ store, client })
    expect(res.pushed).toBe(1)
    expect(res.lastSeq).toBe(4)
    expect((await store.getDocument(entityOther))?.content).toBe('# Other Device seq 2')
    expect((await store.getDocument(entityPage2))?.content).toBe('# Page 2 Delta seq 4')
  })

  it('용량 초과 시 본문과 전송 대기열을 원자 롤백하고, 전송 중 후속 편집이 생겨도 localDirty와 새 대기열을 보존한다', async () => {
    // 1. 용량 한도 5바이트에서 기존 대기 본문 'b'(doc 1B + outbox 1B = 2B) 유지 중 'cccc'(4B+4B=8B > 5B) 저장 시도 -> 원자 롤백!
    const quotaStore = new InMemoryOfflineSyncStore('test:atomic-quota', 5)
    const entityId = '01985000-0000-7000-8000-000000003001'
    await quotaStore.putDocument({
      entityId,
      path: 'team/small.md',
      revision: 1,
      contentHash: HASH_V1,
      content: 'a',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-27T00:00:00.000Z',
    })
    await saveOfflineDocumentEdit(quotaStore, entityId, 'b')
    await expect(saveOfflineDocumentEdit(quotaStore, entityId, 'cccc')).rejects.toThrow(
      OfflineStorageQuotaError,
    )
    expect((await quotaStore.getDocument(entityId))?.content).toBe('b')
    const outboxAfterQuota = await quotaStore.listOutbox()
    expect(outboxAfterQuota).toHaveLength(1)
    expect(outboxAfterQuota[0]?.contentUtf8).toBe('b')

    // 2. 전송 중 후속 편집('edit-2')이 발생하면 이전 응답('edit-1')이 localDirty를 false로 끄지 않고
    //    후속 outbox의 baseRevision/baseHash를 최신 서버 rev로 갱신해야 함
    const raceStore = new InMemoryOfflineSyncStore('test:inflight-edit')
    await raceStore.putMeta({
      key: 'sync',
      syncVaultId: '01985000-0000-7000-8000-000000000001',
      logGeneration: '01985000-0000-7000-8000-000000000010',
      lastSeq: 1,
      deviceId: '01985000-0000-7000-8000-000000000023',
      deviceToken: null,
      updatedAt: '2026-12-27T00:00:00.000Z',
    })
    await raceStore.putDocument({
      entityId,
      path: 'team/race.md',
      revision: 1,
      contentHash: HASH_V1,
      content: 'base',
      pinned: true,
      localDirty: false,
      updatedAt: '2026-12-27T00:00:00.000Z',
    })
    await saveOfflineDocumentEdit(raceStore, entityId, 'edit-1')

    let submittedOp1 = false
    const raceClient: SyncApiClient = {
      registerDevice: vi.fn(),
      revokeDevice: vi.fn(),
      getSnapshot: vi.fn(),
      getChanges: vi.fn().mockResolvedValue({
        kind: 'ok' as const,
        page: {
          sync_vault_id: '01985000-0000-7000-8000-000000000001',
          log_generation: '01985000-0000-7000-8000-000000000010',
          next_cursor: 1,
          has_more: false,
          events: [],
        },
      }),
      submitOperation: vi.fn().mockImplementation(async (_token, opId) => {
        if (!submittedOp1) {
          submittedOp1 = true
          // 전송이 진행되는 도중에 사용자가 후속 편집('edit-2')을 저장!
          await saveOfflineDocumentEdit(raceStore, entityId, 'edit-2')
        }
        return {
          kind: 'ok' as const,
          receipt: {
            operation_id: opId,
            entity_id: entityId,
            kind: 'markdown',
            revision: 2,
            path: 'team/race.md',
            content_hash: HASH_V2,
            deleted: false,
            change_seq: 2,
            replayed: false,
          },
        }
      }),
      getBlobText: vi.fn(),
    }

    await runPwaSyncCycle({ store: raceStore, client: raceClient })
    const docAfterRace = await raceStore.getDocument(entityId)
    expect(docAfterRace?.content).toBe('edit-2')
    expect(docAfterRace?.localDirty).toBe(true)
    expect(docAfterRace?.revision).toBe(2)
    expect(docAfterRace?.contentHash).toBe(HASH_V2)

    const remainingOutbox = await raceStore.listOutbox()
    expect(remainingOutbox).toHaveLength(1)
    expect(remainingOutbox[0]?.contentUtf8).toBe('edit-2')
    expect(remainingOutbox[0]?.baseRevision).toBe(2)
    expect(remainingOutbox[0]?.baseHash).toBe(HASH_V2)
  })
})
