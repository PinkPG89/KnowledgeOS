/**
 * [File Tree Domain Models]
 * 
 * 파일 시스템 노드(디렉토리/파일), 트리 리스팅 응답 및
 * 디렉토리별 지연 로딩(Lazy Loading) 상태 모델 정의입니다.
 */

/** 노드 종별 ('directory' | 'file') */
export type TreeNodeKind = 'directory' | 'file'

/** 파일 트리 단일 노드 */
export interface TreeNode {
  kind: TreeNodeKind
  name: string
  path: string
  size?: number
  modifiedAt: string
}

/** 백엔드 `/api/tree` 응답 객체 */
export interface TreeListing {
  path: string
  entries: TreeNode[]
}

/** 디렉토리 로딩 상태 */
export type DirectoryLoadStatus = 'idle' | 'loading' | 'loaded' | 'error'

/** 트리 로딩 에러 */
export interface TreeLoadError {
  code: string
  message: string
  retryable: boolean
}

/** 개별 디렉토리 노드의 펼침/자식 노드 관리 상태 */
export interface TreeDirectoryState {
  childPaths: string[]
  loadStatus: DirectoryLoadStatus
  expanded: boolean
  error: TreeLoadError | null
}

export type TreeLoadResult = { ok: true } | { ok: false; error: TreeLoadError }

