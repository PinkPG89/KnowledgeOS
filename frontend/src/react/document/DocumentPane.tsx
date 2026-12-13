import { useMemo, useRef, useState, type MouseEvent } from 'react'

import { renderMarkdown } from '@/services/markdownRenderer'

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

type FormatTool = { label: string; text: string } & (
  | { kind: 'wrap'; before: string; after: string }
  | { kind: 'prefix-heading' | 'prefix-lines'; prefix: string }
  | { kind: 'number-lines' }
  | { kind: 'insert-rule' }
)

const FORMAT_TOOLS: FormatTool[] = [
  { label: '제목 추가', text: 'H1', kind: 'prefix-heading', prefix: '# ' },
  { label: '두 번째 수준 제목 추가', text: 'H2', kind: 'prefix-heading', prefix: '## ' },
  { label: '굵게', text: 'B', kind: 'wrap', before: '**', after: '**' },
  { label: '기울임', text: '𝑰', kind: 'wrap', before: '*', after: '*' },
  { label: '취소선', text: 'S̶', kind: 'wrap', before: '~~', after: '~~' },
  { label: '인라인 코드', text: '</>', kind: 'wrap', before: '`', after: '`' },
  { label: '목록 추가', text: '• 목록', kind: 'prefix-lines', prefix: '- ' },
  { label: '번호 목록 추가', text: '1.', kind: 'number-lines' },
  { label: '할 일 추가', text: '☑ 할 일', kind: 'prefix-lines', prefix: '- [ ] ' },
  { label: '인용문 추가', text: '❯ 인용', kind: 'prefix-lines', prefix: '> ' },
  { label: '링크 추가', text: '↗ 링크', kind: 'wrap', before: '[', after: ']()' },
  { label: '코드 블록 추가', text: '{ }', kind: 'wrap', before: '```\n', after: '\n```' },
  { label: '구분선 추가', text: '―', kind: 'insert-rule' },
]

export default function DocumentPane({ access, path, onDirtyChange, onOpen }: DocumentPaneProps) {
  const { canEdit } = access
  const [mode, setMode] = useState<'edit' | 'preview'>('preview')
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
  const editing = canEdit && mode === 'edit' && !state.recoveredDraft
  const { editorHost, editorView, compositionActive } = useCodeMirrorEditor({
    documentPath: state.document?.path ?? null,
    draft: state.draft,
    editing,
    onDraftChange: onEditorDraftChange,
    composingRef,
  })

  function resumeDraft() {
    resumeRecoveredDraft()
    setMode('edit')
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
    () => (editing ? '' : renderMarkdown(state.draft)),
    [editing, state.draft],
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
    const nextPath = resolveMarkdownLink(currentPath, link.getAttribute('href') ?? '')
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
              </p>
              <div className="react-document__actions">
                <div className="react-document__mode" role="group" aria-label="문서 표시 방식">
                  <button
                    type="button"
                    aria-pressed={editing}
                    disabled={state.recoveredDraft !== null}
                    onClick={() => setMode('edit')}
                  >
                    편집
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
          <div className="react-document__workspace">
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
              </div>
              <div ref={editorHost} className="react-document__editor-host" />
            </div>
            <article
              className="react-document__preview"
              aria-label="Markdown 미리보기"
              hidden={editing}
              onClick={handlePreviewClick}
              dangerouslySetInnerHTML={{ __html: renderedHtml }}
            />
          </div>
          <footer className="react-document__footer">
            SHA-256 · <code>{state.document.hash}</code>
            {canEdit && <span>⌘/Ctrl + S 저장</span>}
          </footer>
        </article>
      )}
    </section>
  )
}
