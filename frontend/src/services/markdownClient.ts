/**
 * [Markdown File CRUD API HTTP Client Service]
 * 
 * 백엔드의 파일 REST API (`/api/files/*`)를 통해 마크다운 문서를 
 * 읽기(GET), 생성(POST), 수정(PUT - optimistic concurrency baseHash 지원)하는 서비스 모듈입니다.
 */

import type { MarkdownDocument } from '@/models/markdown'
import { encodeCanonicalPath, isMarkdownPath, isRfc3339Milliseconds } from '@/utils/canonicalPath'

type Fetcher = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>

/** Markdown 읽기 및 수정 클라이언트 인터페이스 */
export interface MarkdownClient {
  readFile(path: string, signal?: AbortSignal): Promise<MarkdownDocument>
  updateFile(
    path: string,
    content: string,
    baseHash: string,
    signal?: AbortSignal,
  ): Promise<MarkdownDocument>
}

/** Markdown 신규 생성 클라이언트 인터페이스 */
export interface MarkdownCreateClient {
  createFile(path: string, content: string, signal?: AbortSignal): Promise<MarkdownDocument>
}

/** Markdown API 통신 에러 클래스 (Optimistic Lock 충돌 시 currentHash 포함) */
export class MarkdownClientError extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly status: number | null,
    readonly currentHash: string | null = null,
  ) {
    super(message)
    this.name = 'MarkdownClientError'
  }
}

/** HTTP 기반 Markdown API 클라이언트 구현체 */
export class HttpMarkdownClient implements MarkdownClient, MarkdownCreateClient {
  constructor(
    private readonly fetcher: Fetcher = (...arguments_) => globalThis.fetch(...arguments_),
  ) {}

  /** 지정 경로의 Markdown 문서 내용 및 메타데이터 읽기 (GET /api/files/{path}) */
  async readFile(path: string, signal?: AbortSignal): Promise<MarkdownDocument> {
    if (!isMarkdownPath(path)) {
      throw new MarkdownClientError('invalid_path', '올바른 Markdown 경로가 아닙니다.', 400)
    }

    let response: Response
    try {
      response = await this.fetcher(`/api/files/${encodeCanonicalPath(path)}`, {
        headers: { Accept: 'application/json' },
        signal,
      })
    } catch (error) {
      if (signal?.aborted || (error instanceof DOMException && error.name === 'AbortError')) {
        throw new MarkdownClientError('request_aborted', 'Markdown 요청이 취소되었습니다.', null)
      }
      throw new MarkdownClientError('network_error', 'Markdown API에 연결할 수 없습니다.', null)
    }

    const body = await readJson(response)
    if (!response.ok) throw parseApiError(response.status, body)
    return parseMarkdownDocument(body, path)
  }

  /** 새로운 Markdown 문서 생성 (POST /api/files) */
  async createFile(path: string, content: string, signal?: AbortSignal): Promise<MarkdownDocument> {
    if (!isMarkdownPath(path)) {
      throw new MarkdownClientError('invalid_path', '올바른 Markdown 경로가 아닙니다.', 400)
    }

    let response: Response
    try {
      response = await this.fetcher('/api/files', {
        method: 'POST',
        headers: {
          Accept: 'application/json',
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({ path, content }),
        signal,
      })
    } catch (error) {
      if (signal?.aborted || (error instanceof DOMException && error.name === 'AbortError')) {
        throw new MarkdownClientError('request_aborted', 'Markdown 요청이 취소되었습니다.', null)
      }
      throw new MarkdownClientError('network_error', 'Markdown API에 연결할 수 없습니다.', null)
    }

    const body = await readJson(response)
    if (!response.ok) throw parseApiError(response.status, body)
    if (response.status !== 201) throw invalidResponse()

    const document = parseMarkdownDocument(body, path)
    if (document.content !== content) throw invalidResponse()
    return document
  }

  /** 기존 Markdown 문서 낙관적 락 기반 업데이트 (PUT /api/files/{path}) */
  async updateFile(
    path: string,
    content: string,
    baseHash: string,
    signal?: AbortSignal,
  ): Promise<MarkdownDocument> {
    if (!isMarkdownPath(path)) {
      throw new MarkdownClientError('invalid_path', '올바른 Markdown 경로가 아닙니다.', 400)
    }
    if (!isSha256Hash(baseHash)) {
      throw new MarkdownClientError('invalid_base_hash', '올바른 기준 hash가 아닙니다.', 400)
    }

    let response: Response
    try {
      response = await this.fetcher(`/api/files/${encodeCanonicalPath(path)}`, {
        method: 'PUT',
        headers: {
          Accept: 'application/json',
          'Content-Type': 'application/json',
        },
        body: JSON.stringify({ content, base_hash: baseHash }),
        signal,
      })
    } catch (error) {
      if (signal?.aborted || (error instanceof DOMException && error.name === 'AbortError')) {
        throw new MarkdownClientError('request_aborted', 'Markdown 요청이 취소되었습니다.', null)
      }
      throw new MarkdownClientError('network_error', 'Markdown API에 연결할 수 없습니다.', null)
    }

    const body = await readJson(response)
    if (!response.ok) throw parseApiError(response.status, body)
    return parseMarkdownDocument(body, path)
  }
}

const httpMarkdownClient = new HttpMarkdownClient()
export const markdownClient: MarkdownClient = httpMarkdownClient
export const markdownCreateClient: MarkdownCreateClient = httpMarkdownClient

/** JSON 파싱 헬퍼 */
async function readJson(response: Response): Promise<unknown> {
  try {
    return await response.json()
  } catch {
    throw new MarkdownClientError(
      'invalid_response',
      'Markdown API가 올바른 JSON을 반환하지 않았습니다.',
      response.status,
    )
  }
}

/** API 에러 파싱 */
function parseApiError(status: number, body: unknown): MarkdownClientError {
  if (!isRecord(body) || !isRecord(body.error)) {
    return new MarkdownClientError('http_error', 'Markdown API 요청이 실패했습니다.', status)
  }

  const code = typeof body.error.code === 'string' ? body.error.code : 'http_error'
  const message =
    typeof body.error.message === 'string'
      ? body.error.message
      : 'Markdown API 요청이 실패했습니다.'
  const currentHash =
    isRecord(body.error.details) && isSha256Hash(body.error.details.current_hash)
      ? body.error.details.current_hash
      : null
  return new MarkdownClientError(code, message, status, currentHash)
}

/** MarkdownDocument JSON Schema 구조 검증 및 모델 인스턴스화 */
function parseMarkdownDocument(body: unknown, requestedPath: string): MarkdownDocument {
  if (
    !isRecord(body) ||
    body.path !== requestedPath ||
    typeof body.content !== 'string' ||
    typeof body.hash !== 'string' ||
    typeof body.size !== 'number' ||
    typeof body.modified_at !== 'string'
  ) {
    throw invalidResponse()
  }

  if (
    !isSha256Hash(body.hash) ||
    !Number.isSafeInteger(body.size) ||
    body.size < 0 ||
    new TextEncoder().encode(body.content).byteLength !== body.size ||
    !isRfc3339Milliseconds(body.modified_at)
  ) {
    throw invalidResponse()
  }

  return {
    path: requestedPath,
    content: body.content,
    hash: body.hash,
    size: body.size,
    modifiedAt: body.modified_at,
  }
}

function isSha256Hash(value: unknown): value is string {
  return typeof value === 'string' && /^sha256:[0-9a-f]{64}$/.test(value)
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function invalidResponse(): MarkdownClientError {
  return new MarkdownClientError(
    'invalid_response',
    'Markdown API 응답이 예상한 schema와 일치하지 않습니다.',
    null,
  )
}

