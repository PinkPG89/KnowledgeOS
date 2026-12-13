/**
 * [Markdown Document & State Models]
 * 
 * 마크다운 문서 메타데이터, 저장/로딩 상태 타입, 
 * 낙관적 락(Optimistic Concurrency) 및 IndexedDB Draft 모델 정의입니다.
 */

/** 서버에 저장된 Markdown 문서 데이터 모델 */
export interface MarkdownDocument {
  path: string
  content: string
  hash: string
  size: number
  modifiedAt: string
}

/** 문서 로딩 상태 */
export type DocumentLoadStatus = 'idle' | 'loading' | 'loaded' | 'error'

/** 문서 로딩 에러 */
export interface DocumentLoadError {
  code: string
  message: string
  retryable: boolean
}

/** 문서 저장 상태 (clean: 변경 없음, dirty: 수정됨, conflict: 충돌 발생 등) */
export type DocumentSaveStatus = 'clean' | 'dirty' | 'saving' | 'conflict' | 'error'

/** 문서 저장 실패 에러 객체 */
export interface DocumentSaveError {
  code: string
  message: string
  retryable: boolean
  currentHash: string | null
}

/** 브라우저 Draft 복구 상태 */
export type DraftRecoveryStatus = 'none' | 'available' | 'conflict'

/** 브라우저 Draft 백업 저장 상태 */
export type DraftBackupStatus = 'idle' | 'pending' | 'saved' | 'error'

/** IndexedDB에 보관되는 브라우저 임시 저장(Draft) 모델 */
export interface BrowserDraft {
  path: string
  baseHash: string
  content: string
  updatedAt: string
}

