import { type FormEvent, useState } from 'react'

import type { AiDraftClient, GroundedDraft } from '@/services/aiDraftClient'

export interface AiDraftPanelProps {
  client?: AiDraftClient
  canEdit: boolean
  root: string
  onOpen: (path: string) => void
}

export default function AiDraftPanel({ client, canEdit, root, onOpen }: AiDraftPanelProps) {
  const [query, setQuery] = useState('')
  const [draft, setDraft] = useState<GroundedDraft | null>(null)
  const [content, setContent] = useState('')
  const [targetPath, setTargetPath] = useState('')
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState('')
  const [error, setError] = useState('')

  async function handleGenerate(event: FormEvent) {
    event.preventDefault()
    if (!client || !query.trim()) return
    setBusy(true)
    setError('')
    setStatus('')
    try {
      const result = await client.generateDraft(query.trim())
      setDraft(result)
      setContent(result.draft_markdown)
      const prefix = root ? `${root}/` : ''
      setTargetPath(`${prefix}${result.title}.md`)
    } catch {
      setError('근거 초안을 생성하지 못했습니다.')
    } finally {
      setBusy(false)
    }
  }

  async function handleAccept() {
    if (!client || !canEdit || !draft || !targetPath.trim()) return
    setBusy(true)
    setError('')
    setStatus('')
    try {
      const markdownCitations = draft.citations
        .map((c) => c.path)
        .filter((p): p is string => Boolean(p))
      const accepted = await client.acceptDraft(targetPath.trim(), content, markdownCitations)
      setStatus(`채택 완료: ${accepted.path}`)
      onOpen(accepted.path)
    } catch {
      setError('초안을 채택하여 저장하지 못했습니다.')
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="navigation__panel" aria-label="AI 근거 초안">
      <form onSubmit={(event) => void handleGenerate(event)} style={{ display: 'grid', gap: 6 }}>
        <label>
          검색 질의
          <input
            type="text"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="원본 근거를 찾을 키워드"
            disabled={busy || !client}
          />
        </label>
        <button type="submit" disabled={busy || !client || !query.trim()}>
          {busy ? '생성 중…' : '근거 초안 만들기'}
        </button>
      </form>

      {error && <p role="alert">{error}</p>}
      {status && <p role="status">{status}</p>}

      {draft && (
        <div style={{ marginTop: 10, display: 'grid', gap: 8 }}>
          <div>
            <strong>인용 원본 ({draft.citations.length}건)</strong>
            <ul
              style={{ listStyle: 'none', padding: 0, margin: '4px 0 0', display: 'grid', gap: 4 }}
            >
              {draft.citations.map((citation, index) => (
                <li key={`${citation.path ?? citation.object_id ?? index}`}>
                  {citation.path ? (
                    <button
                      type="button"
                      onClick={() => onOpen(citation.path!)}
                      style={{ textAlign: 'left', width: '100%' }}
                    >
                      {citation.title} ({citation.path})
                    </button>
                  ) : (
                    <span>
                      {citation.title} ({citation.object_id})
                    </span>
                  )}
                </li>
              ))}
            </ul>
          </div>

          <label>
            초안 본문
            <textarea
              rows={8}
              value={content}
              onChange={(event) => setContent(event.target.value)}
              readOnly={!canEdit}
              style={{ width: '100%' }}
            />
          </label>

          {canEdit && (
            <div style={{ display: 'grid', gap: 6 }}>
              <label>
                저장 경로
                <input
                  type="text"
                  value={targetPath}
                  onChange={(event) => setTargetPath(event.target.value)}
                  disabled={busy}
                />
              </label>
              <button
                type="button"
                disabled={busy || !targetPath.trim()}
                onClick={() => void handleAccept()}
              >
                노트로 채택
              </button>
            </div>
          )}
        </div>
      )}
    </section>
  )
}
