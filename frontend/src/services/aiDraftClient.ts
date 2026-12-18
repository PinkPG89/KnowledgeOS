export interface GroundedCitation {
  source_kind: 'markdown' | 'ink_object'
  path?: string
  object_id?: string
  title: string
  snippet: string
  hash: string
}

export interface GroundedDraft {
  query: string
  title: string
  citations: GroundedCitation[]
  draft_markdown: string
}

export interface AcceptedDraftResult {
  path: string
  content: string
  hash: string
}

export interface AiDraftClient {
  generateDraft(query: string, title?: string): Promise<GroundedDraft>
  acceptDraft(path: string, content: string, citations: string[]): Promise<AcceptedDraftResult>
}

export class HttpAiDraftClient implements AiDraftClient {
  constructor(private readonly fetchImpl: typeof fetch = fetch) {}

  async generateDraft(query: string, title?: string): Promise<GroundedDraft> {
    const response = await this.fetchImpl('/api/ai/drafts', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ query, ...(title ? { title } : {}) }),
      cache: 'no-store',
    })
    if (!response.ok) {
      throw new Error(`Grounded draft failed (${response.status})`)
    }
    return (await response.json()) as GroundedDraft
  }

  async acceptDraft(
    path: string,
    content: string,
    citations: string[],
  ): Promise<AcceptedDraftResult> {
    const response = await this.fetchImpl('/api/ai/drafts/accept', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path, content, citations }),
      cache: 'no-store',
    })
    if (!response.ok) {
      throw new Error(`Draft accept failed (${response.status})`)
    }
    return (await response.json()) as AcceptedDraftResult
  }
}
