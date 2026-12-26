import { useEffect, useMemo, useRef, useState, type MouseEvent } from 'react'

import { renderMarkdown } from '@/services/markdownRenderer'
import type { DocumentMetadata, ResolvedDocumentLink } from '@/services/vaultOpsClient'

import { isRetryable, resolveMarkdownLink } from './document'
import { useCodeMirrorEditor } from './useCodeMirrorEditor'
import { useDocumentWorkflow } from './useDocumentWorkflow'
import type { WorkspaceAccess } from '../session/webSession'
import './document.css'

export interface DocumentPaneProps {
  access: WorkspaceAccess
  path: string
  onDirtyChange: (dirty: boolean) => void
  onOpen: (path: string) => void
}

interface DisambiguationPrompt {
  label: string
  targetKind: 'note' | 'attachment'
  candidates: string[]
}

interface AttachmentPreviewState {
  path: string
  contentType: string
  sha256: string
  size: number
  objectUrl: string
}

type FormatTool = { label: string; text: string } & (
  | { kind: 'wrap'; before: string; after: string }
  | { kind: 'prefix-heading' | 'prefix-lines'; prefix: string }
  | { kind: 'number-lines' }
  | { kind: 'insert-rule' }
  | { kind: 'insert-block'; block: string }
)

const FORMAT_TOOLS: FormatTool[] = [
  { label: '제목 추가', text: 'H1', kind: 'prefix-heading', prefix: '# ' },
  { label: '두 번째 수준 제목 추가', text: 'H2', kind: 'prefix-heading', prefix: '## ' },
  { label: '굵게', text: 'B', kind: 'wrap', before: '**', after: '**' },
  { label: '기울임', text: '𝑰', kind: 'wrap', before: '*', after: '*' },
  { label: '취소선', text: 'S̶', kind: 'wrap', before: '~~', after: '~~' },
  { label: '형광펜 강조', text: '==', kind: 'wrap', before: '==', after: '==' },
  { label: '인라인 코드', text: '</>', kind: 'wrap', before: '`', after: '`' },
  { label: '목록 추가', text: '• 목록', kind: 'prefix-lines', prefix: '- ' },
  { label: '번호 목록 추가', text: '1.', kind: 'number-lines' },
  { label: '할 일 추가', text: '☑ 할 일', kind: 'prefix-lines', prefix: '- [ ] ' },
  { label: '인용문 추가', text: '❯ 인용', kind: 'prefix-lines', prefix: '> ' },
  {
    label: '콜아웃 추가',
    text: '[!NOTE]',
    kind: 'insert-block',
    block: '> [!NOTE] 핵심 메모\n> 내용을 정리하세요.\n',
  },
  { label: '내부 노트 위키링크', text: '[[노트]]', kind: 'wrap', before: '[[', after: ']]' },
  { label: '링크 추가', text: '↗ 링크', kind: 'wrap', before: '[', after: ']()' },
  { label: '코드 블록 추가', text: '{ }', kind: 'wrap', before: '```\n', after: '\n```' },
  {
    label: '표 추가',
    text: '⊞ 표',
    kind: 'insert-block',
    block: '| 항목 | 내용 |\n| --- | --- |\n| 값 1 | 설명 |\n',
  },
  { label: '구분선 추가', text: '―', kind: 'insert-rule' },
]

export default function DocumentPane({ access, path, onDirtyChange, onOpen }: DocumentPaneProps) {
  const { canEdit, vaultOpsClient } = access
  const [mode, setMode] = useState<'edit' | 'split' | 'preview'>('preview')
  const [outlineOpen, setOutlineOpen] = useState(false)
  const [metadata, setMetadata] = useState<DocumentMetadata | null>(null)
  const [disambiguation, setDisambiguation] = useState<DisambiguationPrompt | null>(null)
  const [attachmentPreview, setAttachmentPreview] = useState<AttachmentPreviewState | null>(null)
  const [linkNotice, setLinkNotice] = useState('')
  const previewContainerRef = useRef<HTMLElement>(null)
  const composingRef = useRef(false)
  const workflow = useDocumentWorkflow(access, path, onDirtyChange, composingRef)
  const {
    state,
    dirty,
    setReloadKey,
    saveDocument,
    onEditorDraftChange,
    resumeRecoveredDraft,
    discardRecoveredDraft,
    discardAndReload,
  } = workflow
  const editing = canEdit && (mode === 'edit' || mode === 'split') && !state.recoveredDraft
  const previewing = !editing || mode === 'split'
  const { editorHost, editorView, compositionActive, toggleSearch } = useCodeMirrorEditor({
    documentPath: state.document?.path ?? null,
    draft: state.draft,
    editing,
    onDraftChange: onEditorDraftChange,
    composingRef,
  })

  const loadedDocPath = state.phase === 'loaded' ? (state.document?.path ?? null) : null
  const loadedDocHash = state.phase === 'loaded' ? (state.document?.hash ?? null) : null

  useEffect(() => {
    setDisambiguation(null)
    setLinkNotice('')
    setAttachmentPreview((prev) => {
      if (prev) URL.revokeObjectURL(prev.objectUrl)
      return null
    })
  }, [path])

  useEffect(() => {
    return () => {
      if (attachmentPreview) {
        URL.revokeObjectURL(attachmentPreview.objectUrl)
      }
    }
  }, [attachmentPreview])

  useEffect(() => {
    if (!vaultOpsClient || !loadedDocPath || loadedDocPath !== path) {
      setMetadata(null)
      return
    }
    const controller = new AbortController()
    void vaultOpsClient
      .readMetadata(loadedDocPath, controller.signal)
      .then((loaded) => {
        if (!controller.signal.aborted) setMetadata(loaded)
      })
      .catch(() => {
        if (!controller.signal.aborted) setMetadata(null)
      })
    return () => controller.abort()
  }, [vaultOpsClient, loadedDocPath, loadedDocHash, path])

  function resumeDraft() {
    resumeRecoveredDraft()
    setMode('edit')
  }

  async function openAttachmentPreview(targetPath: string) {
    if (!vaultOpsClient) return
    setLinkNotice('')
    setDisambiguation(null)
    try {
      const loaded = await vaultOpsClient.readAttachment(targetPath)
      const objectUrl = URL.createObjectURL(loaded.blob)
      setAttachmentPreview((prev) => {
        if (prev) URL.revokeObjectURL(prev.objectUrl)
        return {
          path: loaded.path,
          contentType: loaded.contentType,
          sha256: loaded.sha256,
          size: loaded.size,
          objectUrl,
        }
      })
    } catch (err) {
      setLinkNotice(err instanceof Error ? err.message : '첨부파일을 열지 못했습니다.')
    }
  }

  function activateResolvedLink(resolved: ResolvedDocumentLink) {
    setLinkNotice('')
    if (resolved.status === 'unresolved') {
      setDisambiguation(null)
      setLinkNotice(`연결 대상 '${resolved.target}'을(를) 현재 권한 범위에서 찾지 못했습니다.`)
      return
    }
    if (resolved.status === 'ambiguous') {
      setDisambiguation({
        label: resolved.label,
        targetKind: resolved.target_kind,
        candidates: resolved.candidates,
      })
      return
    }
    const first = resolved.candidates[0]
    if (!first) return
    setDisambiguation(null)
    if (resolved.target_kind === 'attachment') {
      void openAttachmentPreview(first)
    } else {
      onOpen(first)
    }
  }

  function scrollToHeadingText(headingText: string) {
    const host = previewContainerRef.current
    if (!host) return
    const headings = host.querySelectorAll('h1, h2, h3, h4, h5, h6')
    const normalized = headingText.trim().toLowerCase()
    for (const el of headings) {
      if (el.textContent?.trim().toLowerCase() === normalized) {
        el.scrollIntoView({ behavior: 'smooth', block: 'start' })
        return
      }
    }
  }

  function applyToolbar(tool: FormatTool) {
    const view = editorView.current
    if (!view || composingRef.current) return

    const { doc, selection } = view.state
    const { main } = selection

    if (tool.kind === 'wrap') {
      const insert = tool.before + doc.sliceString(main.from, main.to) + tool.after
      view.dispatch({
        changes: { from: main.from, to: main.to, insert },
        selection: { anchor: main.from + tool.before.length, head: main.to + tool.before.length },
      })
    } else if (tool.kind === 'insert-rule') {
      const line = doc.lineAt(main.head)
      const rule = line.length ? '---\n' : '---'
      view.dispatch({
        changes: { from: line.from, insert: rule },
        selection: { anchor: line.from + rule.length },
      })
    } else if (tool.kind === 'insert-block') {
      const line = doc.lineAt(main.head)
      const prefix = line.length ? '\n' : ''
      const insert = prefix + tool.block
      view.dispatch({
        changes: { from: line.to, insert },
        selection: { anchor: line.to + insert.length },
      })
    } else {
      const first = doc.lineAt(tool.kind === 'prefix-heading' ? main.head : main.from)
      const end =
        main.to > main.from && doc.lineAt(main.to).from === main.to ? main.to - 1 : main.to
      const last = tool.kind === 'prefix-heading' ? first : doc.lineAt(end)
      const changes = []
      for (let number = first.number; number <= last.number; number += 1) {
        const prefix = tool.kind === 'number-lines' ? `${number - first.number + 1}. ` : tool.prefix
        changes.push({ from: doc.line(number).from, insert: prefix })
      }
      view.dispatch({ changes })
    }
    view.focus()
  }

  const renderedHtml = useMemo(
    () => (previewing ? renderMarkdown(state.draft) : ''),
    [previewing, state.draft],
  )

  const liveSummary = useMemo(
    () => summarizeLiveDraft(state.draft, metadata),
    [state.draft, metadata],
  )

  function handlePreviewClick(event: MouseEvent<HTMLElement>) {
    const target = event.target
    if (!(target instanceof Element)) return
    const copyButton = target.closest<HTMLButtonElement>('[data-copy-code]')
    if (copyButton) {
      const code =
        copyButton.closest('.markdown-code-block')?.querySelector('pre code')?.textContent ?? ''
      void navigator.clipboard?.writeText(code).then(
        () => {
          copyButton.textContent = '복사됨'
        },
        () => {
          copyButton.textContent = '복사 실패'
        },
      )
      return
    }
    const link = target.closest<HTMLAnchorElement>('a[href]')
    const currentPath = state.document?.path
    if (!link || !currentPath) return
    const href = link.getAttribute('href') ?? ''

    if (href.startsWith('#attachment:')) {
      event.preventDefault()
      const decodedTarget = decodeURIComponent(href.slice('#attachment:'.length))
      const matched = metadata?.links.find(
        (item) =>
          item.target_kind === 'attachment' &&
          (item.target === decodedTarget || item.label === decodedTarget),
      )
      if (matched) {
        activateResolvedLink(matched)
      } else {
        const parentDir = currentPath.includes('/')
          ? currentPath.slice(0, currentPath.lastIndexOf('/'))
          : ''
        const directPath =
          decodedTarget.includes('/') || !parentDir
            ? decodedTarget
            : `${parentDir}/${decodedTarget}`
        void openAttachmentPreview(directPath)
      }
      return
    }

    if (metadata) {
      const linkLabel = link.textContent?.trim() ?? ''
      const matchedMetaLink = metadata.links.find(
        (item) =>
          item.target_kind === 'note' &&
          (item.label === linkLabel ||
            (href.startsWith('./') &&
              decodeURIComponent(href.slice(2).split('#')[0] ?? '').replace(/\.md$/iu, '') ===
                item.target.replace(/\.md$/iu, ''))),
      )
      if (matchedMetaLink && matchedMetaLink.status !== 'resolved') {
        event.preventDefault()
        activateResolvedLink(matchedMetaLink)
        return
      }
      if (
        matchedMetaLink &&
        matchedMetaLink.status === 'resolved' &&
        matchedMetaLink.candidates[0]
      ) {
        event.preventDefault()
        onOpen(matchedMetaLink.candidates[0])
        return
      }
    }

    const nextPath = resolveMarkdownLink(currentPath, href)
    if (nextPath) {
      event.preventDefault()
      onOpen(nextPath)
    }
  }

  const saveLabel =
    state.savePhase === 'dirty'
      ? '저장되지 않은 변경'
      : state.savePhase === 'saving'
        ? '저장 중'
        : state.savePhase === 'conflict'
          ? '외부 변경 충돌'
          : state.savePhase === 'error'
            ? '저장 실패'
            : '저장됨'

  return (
    <section className="react-document" aria-live="polite">
      {state.phase === 'loading' && (
        <div className="react-document__state" role="status">
          <span className="react-document__spinner" />
          문서를 불러오는 중입니다.
        </div>
      )}
      {state.phase === 'error' && (
        <div className="react-document__state react-document__state--error" role="alert">
          <span className="react-document__eyebrow">{state.error?.code}</span>
          <h1>문서를 열지 못했습니다.</h1>
          <p>{state.error?.message}</p>
          {state.error && isRetryable(state.error) && (
            <button type="button" onClick={() => setReloadKey((value) => value + 1)}>
              다시 시도
            </button>
          )}
        </div>
      )}
      {state.phase === 'loaded' && state.document && state.document.path === path && (
        <article className="react-document__article">
          {path.includes('/') && (
            <div className="react-document__path" aria-label="현재 문서 폴더">
              {path.slice(0, path.lastIndexOf('/'))}
            </div>
          )}
          <header className="react-document__header">
            <div>
              <h1>{state.document.path.split('/').slice(-1)[0]}</h1>
              {liveSummary.tags.length > 0 && (
                <div className="react-document__tags" aria-label="문서 태그">
                  {liveSummary.tags.map((tag) => (
                    <span key={tag} className="markdown-tag">
                      #{tag}
                    </span>
                  ))}
                </div>
              )}
            </div>
            <dl>
              <div>
                <dt>크기</dt>
                <dd>
                  {new Intl.NumberFormat('ko-KR').format(
                    new TextEncoder().encode(state.draft).byteLength,
                  )}{' '}
                  bytes
                </dd>
              </div>
              <div>
                <dt>수정</dt>
                <dd>
                  <time dateTime={state.document.modifiedAt}>
                    {new Date(state.document.modifiedAt).toLocaleString('ko-KR')}
                  </time>
                </dd>
              </div>
              {liveSummary.headings.length > 0 && (
                <div>
                  <dt>목차</dt>
                  <dd>
                    <button
                      type="button"
                      className="react-document__outline-toggle"
                      aria-expanded={outlineOpen}
                      onClick={() => setOutlineOpen((open) => !open)}
                    >
                      {outlineOpen ? '목차 닫기' : `${liveSummary.headings.length}개 섹션`}
                    </button>
                  </dd>
                </div>
              )}
            </dl>
          </header>
          {canEdit && (
            <div className="react-document__controls">
              <p
                className={`react-document__save-state react-document__save-state--${state.savePhase}`}
                role="status"
              >
                <span className="react-document__status-dot" />
                {saveLabel}
                {compositionActive ? (
                  <span>한글 입력 조합 중</span>
                ) : state.backup === 'pending' ? (
                  <span>브라우저 초안 저장 중</span>
                ) : state.backup === 'saved' ? (
                  <span>브라우저 초안 보관됨</span>
                ) : state.backup === 'error' ? (
                  <span>브라우저 초안 저장 실패</span>
                ) : null}
                {liveSummary.tasksTotal > 0 && (
                  <span>
                    할 일 {liveSummary.tasksDone}/{liveSummary.tasksTotal}
                  </span>
                )}
              </p>
              <div className="react-document__actions">
                <div className="react-document__mode" role="group" aria-label="문서 표시 방식">
                  <button
                    type="button"
                    aria-pressed={editing && mode === 'edit'}
                    disabled={state.recoveredDraft !== null}
                    onClick={() => setMode('edit')}
                  >
                    편집
                  </button>
                  <button
                    type="button"
                    aria-pressed={editing && mode === 'split'}
                    disabled={state.recoveredDraft !== null}
                    onClick={() => setMode('split')}
                  >
                    분할
                  </button>
                  <button type="button" aria-pressed={!editing} onClick={() => setMode('preview')}>
                    미리보기
                  </button>
                </div>
                <button
                  className="react-document__save"
                  type="button"
                  disabled={
                    !dirty ||
                    state.savePhase === 'saving' ||
                    state.savePhase === 'conflict' ||
                    compositionActive
                  }
                  onClick={() => void saveDocument()}
                >
                  {state.savePhase === 'saving' ? '저장 중…' : '저장'}
                </button>
              </div>
            </div>
          )}
          {outlineOpen && liveSummary.headings.length > 0 && (
            <nav className="react-document__outline" aria-label="문서 목차">
              <strong>문서 목차 ({liveSummary.headings.length})</strong>
              <ul>
                {liveSummary.headings.map((heading, idx) => (
                  <li key={`${heading.line}-${idx}`} data-level={Math.min(heading.level, 4)}>
                    <button
                      type="button"
                      onClick={() => {
                        if (!previewing) setMode('split')
                        requestAnimationFrame(() => scrollToHeadingText(heading.text))
                      }}
                    >
                      <span>H{heading.level}</span> {heading.text}
                    </button>
                  </li>
                ))}
              </ul>
            </nav>
          )}
          {linkNotice && (
            <div className="react-document__feedback" role="status">
              <div>
                <strong>{linkNotice}</strong>
              </div>
              <button
                type="button"
                className="react-document__secondary"
                onClick={() => setLinkNotice('')}
              >
                닫기
              </button>
            </div>
          )}
          {disambiguation && (
            <div
              className="react-document__feedback"
              role="dialog"
              aria-label="동명 항목 후보 선택"
            >
              <div className="react-document__disambiguation">
                <strong>
                  동명 {disambiguation.targetKind === 'attachment' ? '첨부파일' : '노트'} 선택 ·{' '}
                  &lsquo;{disambiguation.label}&rsquo; ({disambiguation.candidates.length}개)
                </strong>
                <div className="react-document__candidate-list">
                  {disambiguation.candidates.map((candidate) => (
                    <button
                      key={candidate}
                      type="button"
                      onClick={() => {
                        const kind = disambiguation.targetKind
                        setDisambiguation(null)
                        if (kind === 'attachment') {
                          void openAttachmentPreview(candidate)
                        } else {
                          onOpen(candidate)
                        }
                      }}
                    >
                      {candidate}
                    </button>
                  ))}
                </div>
              </div>
              <button
                type="button"
                className="react-document__secondary"
                onClick={() => setDisambiguation(null)}
              >
                닫기
              </button>
            </div>
          )}
          {attachmentPreview && (
            <section className="react-document__attachment" aria-label="첨부파일 미리보기">
              <div className="react-document__attachment-bar">
                <div>
                  <strong>첨부 · {attachmentPreview.path}</strong>
                  <small>
                    {attachmentPreview.contentType} ·{' '}
                    {new Intl.NumberFormat('ko-KR').format(attachmentPreview.size)} bytes
                    {attachmentPreview.sha256 ? ` · ${attachmentPreview.sha256.slice(0, 23)}…` : ''}
                  </small>
                </div>
                <div className="react-document__feedback-actions">
                  <a
                    href={attachmentPreview.objectUrl}
                    download={attachmentPreview.path.split('/').slice(-1)[0] ?? 'attachment'}
                  >
                    원본 내려받기
                  </a>
                  <button
                    type="button"
                    onClick={() =>
                      setAttachmentPreview((prev) => {
                        if (prev) URL.revokeObjectURL(prev.objectUrl)
                        return null
                      })
                    }
                  >
                    닫기
                  </button>
                </div>
              </div>
              {attachmentPreview.contentType.startsWith('image/') ? (
                <img
                  src={attachmentPreview.objectUrl}
                  alt={attachmentPreview.path}
                  className="react-document__attachment-image"
                />
              ) : attachmentPreview.contentType === 'application/pdf' ? (
                <iframe
                  src={attachmentPreview.objectUrl}
                  title={attachmentPreview.path}
                  className="react-document__attachment-pdf"
                />
              ) : null}
            </section>
          )}
          {state.recoveredDraft && (
            <div className="react-document__feedback" role="alert">
              <div>
                <strong>
                  {state.recoveryConflict
                    ? '서버 변경과 충돌하는 브라우저 초안이 있습니다.'
                    : '저장하지 않은 브라우저 초안이 있습니다.'}
                </strong>
                <p>
                  {state.recoveryConflict
                    ? '초안을 자동 적용하지 않았습니다. 내용을 확인한 뒤 복구하거나 폐기할 수 있습니다.'
                    : `${new Date(state.recoveredDraft.updatedAt).toLocaleString('ko-KR')}에 보관된 초안입니다.`}
                </p>
              </div>
              <div className="react-document__feedback-actions">
                <button type="button" onClick={resumeDraft}>
                  {state.recoveryConflict ? '충돌 초안 열기' : '초안 이어쓰기'}
                </button>
                <button
                  className="react-document__secondary"
                  type="button"
                  onClick={() => void discardRecoveredDraft()}
                >
                  초안 폐기
                </button>
              </div>
            </div>
          )}
          {!state.recoveredDraft && state.savePhase === 'conflict' && (
            <div className="react-document__feedback react-document__feedback--danger" role="alert">
              <div>
                <strong>서버의 문서가 먼저 변경되었습니다.</strong>
                <p>현재 초안은 화면과 브라우저 저장소에 보존됩니다. 자동으로 덮어쓰지 않습니다.</p>
              </div>
              <button type="button" onClick={() => void discardAndReload()}>
                초안 버리고 다시 불러오기
              </button>
            </div>
          )}
          {state.savePhase === 'error' && state.saveError && (
            <div className="react-document__feedback react-document__feedback--danger" role="alert">
              <div>
                <strong>{state.saveError.code}</strong>
                <p>{state.saveError.message}</p>
              </div>
              {state.saveError.status === null || state.saveError.status >= 500 ? (
                <button type="button" onClick={() => void saveDocument()}>
                  저장 다시 시도
                </button>
              ) : null}
            </div>
          )}
          <div
            className={`react-document__workspace${editing && mode === 'split' ? ' react-document__workspace--split' : ''}`}
          >
            <div className="react-document__editor" hidden={!editing}>
              <div className="react-document__toolbar" role="group" aria-label="Markdown 서식">
                {FORMAT_TOOLS.map((tool) => (
                  <button
                    key={tool.label}
                    type="button"
                    aria-label={tool.label}
                    title={tool.label}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => applyToolbar(tool)}
                  >
                    {tool.text}
                  </button>
                ))}
                <i aria-hidden="true" />
                <button
                  type="button"
                  aria-label="본문 내 찾기 및 바꾸기"
                  title="본문 내 찾기 및 바꾸기 (⌘/Ctrl + F)"
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={toggleSearch}
                >
                  찾기
                </button>
              </div>
              <div ref={editorHost} className="react-document__editor-host" />
            </div>
            <article
              ref={previewContainerRef}
              className="react-document__preview"
              aria-label="Markdown 미리보기"
              hidden={!previewing}
              onClick={handlePreviewClick}
              dangerouslySetInnerHTML={{ __html: renderedHtml }}
            />
          </div>
          {metadata && (metadata.links.length > 0 || metadata.backlinks.length > 0) && (
            <aside className="react-document__relations" aria-label="연결된 문서 및 백링크">
              {metadata.links.length > 0 && (
                <div className="react-document__relation-group">
                  <strong>연결 및 첨부 · {metadata.links.length}건</strong>
                  <div className="react-document__chip-list">
                    {metadata.links.map((link) => (
                      <button
                        key={link.raw}
                        type="button"
                        data-status={link.status}
                        onClick={() => activateResolvedLink(link)}
                      >
                        {link.target_kind === 'attachment'
                          ? `첨부: ${link.label}`
                          : `↗ ${link.label}`}
                        {link.status === 'ambiguous'
                          ? ` · 동명 ${link.candidates.length}개`
                          : link.status === 'unresolved'
                            ? ' · 없음'
                            : ''}
                      </button>
                    ))}
                  </div>
                </div>
              )}
              {metadata.backlinks.length > 0 && (
                <div className="react-document__relation-group">
                  <strong>백링크 · {metadata.backlinks.length}건</strong>
                  <div className="react-document__chip-list">
                    {metadata.backlinks.map((backlink) => (
                      <button
                        key={`${backlink.path}-${backlink.raw}`}
                        type="button"
                        onClick={() => onOpen(backlink.path)}
                      >
                        {backlink.title} ({backlink.path})
                        {backlink.anchor ? ` → #${backlink.anchor}` : ''}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </aside>
          )}
          <footer className="react-document__footer">
            SHA-256 · <code>{state.document.hash}</code>
            {canEdit && <span>⌘/Ctrl + S 저장</span>}
          </footer>
        </article>
      )}
    </section>
  )
}

function summarizeLiveDraft(
  draft: string,
  metadata: DocumentMetadata | null,
): {
  headings: Array<{ level: number; text: string; line: number }>
  tags: string[]
  tasksDone: number
  tasksTotal: number
} {
  const headings: Array<{ level: number; text: string; line: number }> = []
  const tagSet = new Set<string>(metadata?.tags ?? [])
  let tasksDone = 0
  let tasksTotal = 0

  let body = draft
  const fm = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/u.exec(draft)
  if (fm) {
    const yaml = fm[1] ?? ''
    const tagLine = /^\s*tags?:\s*\[([^\]]*)\]/mu.exec(yaml)
    if (tagLine?.[1]) {
      for (const item of tagLine[1].split(/[,\s]+/u)) {
        const clean = item.replace(/^['"#]+|['"]+$/gu, '').trim()
        if (clean) tagSet.add(clean)
      }
    }
    body = draft.slice(fm[0].length)
  }

  let inFence = false
  const lines = body.split(/\r?\n/u)
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i] ?? ''
    if (/^ {0,3}(?:`{3,}|~{3,})/u.test(line)) {
      inFence = !inFence
      continue
    }
    if (inFence) continue

    const headingMatch = /^\s*(#{1,6})\s+(.+?)\s*#*$/u.exec(line)
    if (headingMatch?.[1] && headingMatch[2]) {
      headings.push({
        level: headingMatch[1].length,
        text: headingMatch[2].replace(/[*_`~=]+/gu, '').trim(),
        line: i + 1,
      })
    }

    const taskMatch = /^\s*[-*+]\s+\[([ xX])\]\s+/u.exec(line)
    if (taskMatch?.[1]) {
      tasksTotal += 1
      if (taskMatch[1].toLowerCase() === 'x') tasksDone += 1
    }

    for (const m of line.matchAll(/(?:^|\s)#([\p{L}\p{N}_/-]*[\p{L}][\p{L}\p{N}_/-]*)/gu)) {
      if (m[1]) tagSet.add(m[1])
    }
  }

  return {
    headings,
    tags: Array.from(tagSet),
    tasksDone,
    tasksTotal,
  }
}
