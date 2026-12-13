import type { BrowserDraft, MarkdownDocument } from '@/models/markdown'
import { MarkdownClientError } from '@/services/markdownClient'
import { encodeCanonicalPath, isMarkdownPath } from '@/utils/canonicalPath'

export type DocumentPhase = 'loading' | 'loaded' | 'error'
export type SavePhase = 'clean' | 'dirty' | 'saving' | 'conflict' | 'error'

export interface DocumentState {
  phase: DocumentPhase
  document: MarkdownDocument | null
  error: MarkdownClientError | null
  draft: string
  draftBaseHash: string | null
  savePhase: SavePhase
  saveError: MarkdownClientError | null
  recoveredDraft: BrowserDraft | null
  recoveryConflict: boolean
  backup: 'idle' | 'pending' | 'saved' | 'error'
}

export function initialDocumentState(phase: DocumentPhase = 'loading'): DocumentState {
  return {
    phase,
    document: null,
    error: null,
    draft: '',
    draftBaseHash: null,
    savePhase: 'clean',
    saveError: null,
    recoveredDraft: null,
    recoveryConflict: false,
    backup: 'idle',
  }
}

export function isDirty(state: DocumentState): boolean {
  return state.document !== null && state.draft !== state.document.content
}

export function resolveMarkdownLink(currentPath: string, href: string): string | null {
  if (!href.trim() || href.startsWith('#') || href.startsWith('/')) return null

  let url: URL
  try {
    url = new URL(href, `https://knowledgeos.invalid/${encodeCanonicalPath(currentPath)}`)
  } catch {
    return null
  }
  if (url.origin !== 'https://knowledgeos.invalid') {
    return null
  }

  const pathPart = href.split(/[?#]/u, 1)[0] ?? ''
  if (!pathPart || pathPart.startsWith('/')) return null
  let decodedSegments: string[]
  try {
    decodedSegments = pathPart.split('/').map(decodeURIComponent)
  } catch {
    return null
  }
  if (decodedSegments.some((segment) => segment.includes('/') || segment.includes('\\')))
    return null

  const segments = currentPath.split('/').slice(0, -1)
  for (const segment of decodedSegments) {
    if (!segment || segment === '.') continue
    if (segment === '..') {
      if (segments.length === 0) return null
      segments.pop()
      continue
    }
    if (segment.includes('/') || segment.includes('\\')) return null
    segments.push(segment)
  }

  const path = segments.join('/')
  return isMarkdownPath(path) ? path : null
}

export function describeError(error: unknown): MarkdownClientError {
  if (error instanceof MarkdownClientError) return error
  return new MarkdownClientError(
    'unexpected_error',
    '문서 처리 중 예상하지 못한 오류가 발생했습니다.',
    null,
  )
}

export function isRetryable(error: MarkdownClientError): boolean {
  return error.code !== 'invalid_path' && (error.status === null || error.status >= 500)
}
