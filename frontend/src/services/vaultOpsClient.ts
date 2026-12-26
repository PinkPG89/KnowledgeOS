import { encodeCanonicalPath } from '@/utils/canonicalPath'

type Fetcher = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>

export interface DocumentHeading {
  level: number
  text: string
  anchor: string
  line: number
}

export interface ResolvedDocumentLink {
  kind: 'markdown' | 'markdown_image' | 'wiki' | 'wiki_embed'
  raw: string
  target: string
  anchor?: string
  label: string
  target_kind: 'note' | 'attachment'
  status: 'resolved' | 'ambiguous' | 'unresolved'
  candidates: string[]
}

export interface DocumentBacklink {
  path: string
  title: string
  raw: string
  anchor?: string
  ambiguous: boolean
}

export interface DocumentMetadata {
  path: string
  title: string
  tags: string[]
  headings: DocumentHeading[]
  links: ResolvedDocumentLink[]
  backlinks: DocumentBacklink[]
}

export interface AttachmentBlob {
  path: string
  contentType: string
  sha256: string
  size: number
  blob: Blob
}

export interface UpdatedLinkSummary {
  path: string
  rewrites: number
}

export interface MoveEntryResult {
  from: string
  to: string
  kind: 'file' | 'directory'
  updated_links: UpdatedLinkSummary[]
}

export interface TrashFileResult {
  path: string
  trashed_path: string
}

export interface TrashEntryItem {
  trashed_path: string
  original_path: string
  trashed_date: string
  size: number
  modified_at: string
}

export interface RestoreTrashResult {
  trashed_path: string
  restored_path: string
}

export interface VaultOpsClient {
  readMetadata(path: string, signal?: AbortSignal): Promise<DocumentMetadata>
  readAttachment(path: string, signal?: AbortSignal): Promise<AttachmentBlob>
  createDirectory(path: string): Promise<string>
  moveEntry(from: string, to: string): Promise<MoveEntryResult>
  trashFile(path: string): Promise<TrashFileResult>
  listTrash(): Promise<TrashEntryItem[]>
  restoreTrash(trashedPath: string, targetPath?: string): Promise<RestoreTrashResult>
}

export class HttpVaultOpsClient implements VaultOpsClient {
  constructor(private readonly fetcher: Fetcher = (...args) => globalThis.fetch(...args)) {}

  async readMetadata(path: string, signal?: AbortSignal): Promise<DocumentMetadata> {
    const response = await this.fetcher(`/api/metadata/${encodeCanonicalPath(path)}`, {
      headers: { Accept: 'application/json' },
      signal,
    })
    if (!response.ok) {
      throw new Error(await extractErrorMessage(response, '문서 메타데이터를 불러오지 못했습니다.'))
    }
    return (await response.json()) as DocumentMetadata
  }

  async readAttachment(path: string, signal?: AbortSignal): Promise<AttachmentBlob> {
    const response = await this.fetcher(`/api/attachments/${encodeCanonicalPath(path)}`, {
      signal,
    })
    if (!response.ok) {
      throw new Error(await extractErrorMessage(response, '첨부파일을 불러오지 못했습니다.'))
    }
    const contentType = response.headers.get('content-type') ?? 'application/octet-stream'
    const sha256 = response.headers.get('x-content-sha256') ?? ''
    const blob = await response.blob()
    return {
      path,
      contentType,
      sha256,
      size: blob.size,
      blob,
    }
  }

  async createDirectory(path: string): Promise<string> {
    const response = await this.fetcher('/api/directories', {
      method: 'POST',
      headers: {
        Accept: 'application/json',
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ path }),
    })
    if (!response.ok) {
      throw new Error(await extractErrorMessage(response, '새 폴더를 생성하지 못했습니다.'))
    }
    const data = (await response.json()) as { path: string }
    return data.path
  }

  async moveEntry(from: string, to: string): Promise<MoveEntryResult> {
    const response = await this.fetcher('/api/move', {
      method: 'POST',
      headers: {
        Accept: 'application/json',
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ from, to }),
    })
    if (!response.ok) {
      throw new Error(
        await extractErrorMessage(response, '항목을 이동하거나 이름을 변경하지 못했습니다.'),
      )
    }
    return (await response.json()) as MoveEntryResult
  }

  async trashFile(path: string): Promise<TrashFileResult> {
    const response = await this.fetcher(`/api/files/${encodeCanonicalPath(path)}`, {
      method: 'DELETE',
      headers: { Accept: 'application/json' },
    })
    if (!response.ok) {
      throw new Error(await extractErrorMessage(response, '문서를 휴지통으로 이동하지 못했습니다.'))
    }
    return (await response.json()) as TrashFileResult
  }

  async listTrash(): Promise<TrashEntryItem[]> {
    const response = await this.fetcher('/api/trash', {
      headers: { Accept: 'application/json' },
    })
    if (!response.ok) {
      throw new Error(await extractErrorMessage(response, '휴지통 목록을 불러오지 못했습니다.'))
    }
    const data = (await response.json()) as { entries: TrashEntryItem[] }
    return data.entries
  }

  async restoreTrash(trashedPath: string, targetPath?: string): Promise<RestoreTrashResult> {
    const response = await this.fetcher('/api/trash/restore', {
      method: 'POST',
      headers: {
        Accept: 'application/json',
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({
        trashed_path: trashedPath,
        ...(targetPath ? { target_path: targetPath } : {}),
      }),
    })
    if (!response.ok) {
      throw new Error(await extractErrorMessage(response, '휴지통에서 문서를 복원하지 못했습니다.'))
    }
    return (await response.json()) as RestoreTrashResult
  }
}

async function extractErrorMessage(response: Response, fallback: string): Promise<string> {
  try {
    const body = (await response.json()) as { error?: { message?: string } }
    if (typeof body?.error?.message === 'string' && body.error.message.trim()) {
      return body.error.message
    }
  } catch {
    // Ignore non-JSON error payloads.
  }
  return fallback
}
