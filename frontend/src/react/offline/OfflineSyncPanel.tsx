import { useCallback, useEffect, useState } from 'react'

import {
  OfflineStorageQuotaError,
  type LocalSearchHit,
  type OfflineConflictRecord,
  type OfflineDocumentRecord,
  type OfflineSyncStore,
} from '@/services/offlineSyncStore'
import {
  resolveOfflineConflict,
  runPwaSyncCycle,
  saveOfflineDocumentEdit,
  SyncAuthExpiredError,
  type SyncApiClient,
} from '@/services/syncClient'

export interface OfflineSyncPanelProps {
  store?: OfflineSyncStore
  client?: SyncApiClient
  canEdit: boolean
  online: boolean
  activePath: string | null
  onOpen: (path: string) => void
}

export default function OfflineSyncPanel({
  store,
  client,
  canEdit,
  online,
  activePath,
  onOpen,
}: OfflineSyncPanelProps) {
  const [documents, setDocuments] = useState<OfflineDocumentRecord[]>([])
  const [outboxCount, setOutboxCount] = useState(0)
  const [conflicts, setConflicts] = useState<OfflineConflictRecord[]>([])
  const [lastSeq, setLastSeq] = useState<number | null>(null)
  const [query, setQuery] = useState('')
  const [searchHits, setSearchHits] = useState<LocalSearchHit[]>([])
  const [editingId, setEditingId] = useState<string | null>(null)
  const [draftContent, setDraftContent] = useState('')
  const [syncing, setSyncing] = useState(false)
  const [statusMessage, setStatusMessage] = useState('')
  const [errorMessage, setErrorMessage] = useState('')

  const reloadStore = useCallback(async () => {
    if (!store) return
    const [docs, outbox, conflictItems, meta] = await Promise.all([
      store.listDocuments(),
      store.listOutbox(),
      store.listConflicts(),
      store.getMeta(),
    ])
    setDocuments(docs)
    setOutboxCount(outbox.length)
    setConflicts(conflictItems)
    setLastSeq(meta?.logGeneration ? meta.lastSeq : null)
  }, [store])

  useEffect(() => {
    void reloadStore()
  }, [reloadStore])

  useEffect(() => {
    if (!store) return
    const trimmed = query.trim()
    if (!trimmed) {
      setSearchHits([])
      return
    }
    let cancelled = false
    void store.searchDocuments(trimmed).then((hits) => {
      if (!cancelled) setSearchHits(hits)
    })
    return () => {
      cancelled = true
    }
  }, [store, query, documents])

  async function handleSync(selectedOnly: boolean) {
    if (!store || !client || syncing) return
    setSyncing(true)
    setErrorMessage('')
    setStatusMessage('')
    try {
      const selectedPaths = selectedOnly && activePath ? new Set<string>([activePath]) : undefined
      const outcome = await runPwaSyncCycle({ store, client, selectedPaths })
      await reloadStore()
      if (outcome.conflicts > 0) {
        setStatusMessage(
          `동기화 완료 (수신 ${outcome.pulled}건, 전송 ${outcome.pushed}건, 충돌 ${outcome.conflicts}건 확인 필요)`,
        )
      } else {
        setStatusMessage(
          `동기화 완료 (수신 ${outcome.pulled}건, 전송 ${outcome.pushed}건, cursor #${outcome.lastSeq})`,
        )
      }
    } catch (err) {
      if (err instanceof OfflineStorageQuotaError || err instanceof SyncAuthExpiredError) {
        setErrorMessage(err.message)
      } else {
        setErrorMessage('동기화에 실패했습니다. 네트워크 상태를 확인하고 다시 시도하세요.')
      }
      await reloadStore()
    } finally {
      setSyncing(false)
    }
  }

  async function handleSaveOfflineEdit(entityId: string) {
    if (!store) return
    setErrorMessage('')
    setStatusMessage('')
    try {
      await saveOfflineDocumentEdit(store, entityId, draftContent)
      setEditingId(null)
      setDraftContent('')
      await reloadStore()
      setStatusMessage(
        '로컬 오프라인 저장소에 변경을 기록했습니다. 연결 시 자동 전송 대기 중입니다.',
      )
    } catch (err) {
      if (err instanceof OfflineStorageQuotaError) {
        setErrorMessage(err.message)
      } else {
        setErrorMessage('오프라인 변경 저장에 실패했습니다.')
      }
    }
  }

  async function handleResolve(entityId: string, resolution: 'keep_local' | 'accept_server') {
    if (!store) return
    setErrorMessage('')
    setStatusMessage('')
    try {
      await resolveOfflineConflict(store, entityId, resolution)
      if (online && client && resolution === 'keep_local') {
        await runPwaSyncCycle({ store, client })
      }
      await reloadStore()
      setStatusMessage(
        resolution === 'keep_local'
          ? '로컬 버전을 유지했습니다.'
          : '서버 최신 버전을 적용했습니다.',
      )
    } catch (err) {
      setErrorMessage(err instanceof Error ? err.message : '충돌 해결 처리 중 오류가 발생했습니다.')
    }
  }

  if (!store) {
    return (
      <section className="offline-sync-panel" aria-label="오프라인 동기화">
        <p role="status">이 브라우저 환경에서는 IndexedDB 오프라인 저장소를 사용할 수 없습니다.</p>
      </section>
    )
  }

  const editingDoc = editingId ? documents.find((doc) => doc.entityId === editingId) : null

  return (
    <section className="offline-sync-panel" aria-label="오프라인 동기화">
      <div className="offline-sync-panel__header">
        <strong>오프라인 보관</strong>
        <span role="status">
          {lastSeq !== null ? `cursor #${lastSeq}` : '초기 동기화 필요'} · 대기 {outboxCount}건 ·
          충돌 {conflicts.length}건
        </span>
      </div>

      <div className="offline-sync-panel__actions">
        <button
          type="button"
          disabled={!online || !client || syncing}
          onClick={() => void handleSync(false)}
        >
          {syncing ? '동기화 중…' : '지금 동기화'}
        </button>
        {activePath && (
          <button
            type="button"
            disabled={!online || !client || syncing}
            onClick={() => void handleSync(true)}
          >
            현재 문서만 보관
          </button>
        )}
      </div>

      {statusMessage && <p role="status">{statusMessage}</p>}
      {errorMessage && <p role="alert">{errorMessage}</p>}

      {conflicts.length > 0 && (
        <div className="offline-sync-panel__conflicts" aria-label="동기화 충돌 목록">
          <h3>충돌 해결 필요 ({conflicts.length})</h3>
          <ul>
            {conflicts.map((conflict) => (
              <li key={conflict.entityId}>
                <div>
                  <strong>{conflict.path}</strong> ({conflict.reason})
                </div>
                <div>
                  <button
                    type="button"
                    onClick={() => void handleResolve(conflict.entityId, 'keep_local')}
                  >
                    로컬 유지
                  </button>
                  <button
                    type="button"
                    disabled={conflict.serverContent === null}
                    onClick={() => void handleResolve(conflict.entityId, 'accept_server')}
                  >
                    서버 버전 적용
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}

      <label className="offline-sync-panel__search">
        오프라인 로컬 검색
        <input
          type="search"
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="보관된 노트 제목·본문 검색"
        />
      </label>

      {query.trim() ? (
        <ul aria-label="오프라인 검색 결과">
          {searchHits.length === 0 ? (
            <li>일치하는 오프라인 문서가 없습니다.</li>
          ) : (
            searchHits.map((hit) => (
              <li key={hit.entityId}>
                <button type="button" onClick={() => onOpen(hit.path)}>
                  {hit.title} {hit.localDirty ? '(전송 대기)' : ''}
                </button>
                {hit.snippet && <p>{hit.snippet}</p>}
              </li>
            ))
          )}
        </ul>
      ) : (
        <ul aria-label="보관된 오프라인 문서">
          {documents.length === 0 ? (
            <li>아직 오프라인 보관된 문서가 없습니다.</li>
          ) : (
            documents.map((doc) => (
              <li key={doc.entityId}>
                <button type="button" onClick={() => onOpen(doc.path)}>
                  {doc.path} (r{doc.revision}) {doc.localDirty ? '· 수정됨' : ''}
                </button>
                {canEdit && (
                  <button
                    type="button"
                    onClick={() => {
                      setEditingId(doc.entityId)
                      setDraftContent(doc.content)
                    }}
                  >
                    오프라인 편집
                  </button>
                )}
              </li>
            ))
          )}
        </ul>
      )}

      {editingDoc && (
        <div className="offline-sync-panel__editor" aria-label="오프라인 빠른 편집">
          <h4>오프라인 편집: {editingDoc.path}</h4>
          <textarea
            aria-label="오프라인 문서 내용"
            rows={6}
            value={draftContent}
            onChange={(event) => setDraftContent(event.target.value)}
          />
          <div>
            <button type="button" onClick={() => void handleSaveOfflineEdit(editingDoc.entityId)}>
              로컬 저장
            </button>
            <button
              type="button"
              onClick={() => {
                setEditingId(null)
                setDraftContent('')
              }}
            >
              취소
            </button>
          </div>
        </div>
      )}
    </section>
  )
}
