import { Fragment, useEffect, useRef, type FormEvent, type KeyboardEvent } from 'react'

import type { TreeDirectoryState } from '@/models/tree'
import type { VisibleTreeItem } from '@/models/treeView'

type DirectoryMap = Record<string, TreeDirectoryState>
type RootDirectory = TreeDirectoryState

export interface FileTreePanelProps {
  canEdit: boolean
  activePath: string | null
  selectedPath: string | null
  focusedPath: string | null
  directories: DirectoryMap
  root: RootDirectory
  visibleItems: VisibleTreeItem[]
  createParent: string | null
  createError: string
  registerRow: (path: string, element: HTMLLIElement | null) => void
  onBeginCreate: () => void
  onRefresh: () => void
  onCreate: (event: FormEvent<HTMLFormElement>) => void
  onCancelCreate: () => void
  onActivate: (path: string) => void
  onFocus: (path: string) => void
  onKeyDown: (event: KeyboardEvent<HTMLLIElement>, index: number) => void
  onLoadDirectory: (path: string, force?: boolean) => void
}

export default function FileTreePanel({
  canEdit,
  activePath,
  selectedPath,
  focusedPath,
  directories,
  root,
  visibleItems,
  createParent,
  createError,
  registerRow,
  onBeginCreate,
  onRefresh,
  onCreate,
  onCancelCreate,
  onActivate,
  onFocus,
  onKeyDown,
  onLoadDirectory,
}: FileTreePanelProps) {
  return (
    <section className="navigation__panel" aria-label="Markdown 파일">
      <div className="navigation__toolbar">
        <span>문서</span>
        <div className="navigation__actions">
          {canEdit && (
            <button
              type="button"
              aria-label="선택 위치에 새 문서"
              disabled={root.loadStatus !== 'loaded' || createParent !== null}
              onClick={onBeginCreate}
            >
              <span aria-hidden="true">＋ 새 문서</span>
            </button>
          )}
          <button
            type="button"
            aria-label="파일 트리 새로고침"
            disabled={root.loadStatus === 'loading'}
            onClick={onRefresh}
          >
            ↻
          </button>
        </div>
      </div>
      {(root.loadStatus === 'idle' || root.loadStatus === 'loading') &&
      visibleItems.length === 0 ? (
        <div className="navigation__state" role="status">
          <span className="navigation__spinner" aria-hidden="true" />
          <strong>Vault를 불러오는 중입니다.</strong>
        </div>
      ) : root.loadStatus === 'error' ? (
        <div className="navigation__state navigation__state--error" role="alert">
          <strong>파일 트리를 불러오지 못했습니다.</strong>
          <p>{root.error?.message}</p>
          <button type="button" onClick={onRefresh}>
            다시 시도
          </button>
        </div>
      ) : visibleItems.length === 0 && createParent === null ? (
        <div className="navigation__state">
          <span aria-hidden="true">◇</span>
          <strong>Vault가 비어 있습니다.</strong>
          <p>Markdown 파일이나 폴더를 추가하면 이곳에 표시됩니다.</p>
        </div>
      ) : (
        <ul
          className="navigation__tree"
          role="tree"
          aria-label="Vault contents"
          aria-busy={root.loadStatus === 'loading'}
        >
          {createParent === '' && (
            <InlineCreate
              parentPath=""
              onSubmit={onCreate}
              onCancel={onCancelCreate}
              error={createError}
            />
          )}
          {visibleItems.map((item, index) => {
            const directory = directories[item.node.path]
            return (
              <Fragment key={item.node.path}>
                <li
                  ref={(element) => {
                    registerRow(item.node.path, element)
                  }}
                  className={`navigation__treeitem${activePath === item.node.path || selectedPath === item.node.path ? ' is-selected' : ''}`}
                  role="treeitem"
                  tabIndex={(focusedPath ?? visibleItems[0]?.node.path) === item.node.path ? 0 : -1}
                  aria-level={item.depth}
                  aria-posinset={item.position}
                  aria-setsize={item.setSize}
                  aria-expanded={
                    item.node.kind === 'directory' ? Boolean(directory?.expanded) : undefined
                  }
                  aria-selected={
                    item.node.kind === 'file'
                      ? activePath === item.node.path || selectedPath === item.node.path
                      : undefined
                  }
                  aria-busy={
                    item.node.kind === 'directory' && directory?.loadStatus === 'loading'
                      ? true
                      : undefined
                  }
                  style={{ '--tree-depth': item.depth } as React.CSSProperties}
                  onClick={() => onActivate(item.node.path)}
                  onFocus={() => onFocus(item.node.path)}
                  onKeyDown={(event) => onKeyDown(event, index)}
                >
                  <span className="navigation__disclosure" aria-hidden="true">
                    {item.node.kind === 'directory' ? (directory?.expanded ? '⌄' : '›') : '·'}
                  </span>
                  <span className="navigation__node-icon" aria-hidden="true">
                    {item.node.kind === 'directory' ? <FolderIcon /> : <FileIcon />}
                  </span>
                  <span className="navigation__name" title={item.node.name}>
                    {item.node.name}
                  </span>
                  {directory?.loadStatus === 'loading' && (
                    <span className="navigation__spinner" aria-hidden="true" />
                  )}
                </li>
                {item.node.kind === 'directory' && createParent === item.node.path && (
                  <li
                    className="navigation__inline-row"
                    role="none"
                    style={{ '--tree-depth': item.depth + 1 } as React.CSSProperties}
                  >
                    <InlineCreate
                      parentPath={item.node.path}
                      onSubmit={onCreate}
                      onCancel={onCancelCreate}
                      error={createError}
                    />
                  </li>
                )}
                {item.node.kind === 'directory' &&
                  directory?.expanded &&
                  directory.loadStatus === 'error' && (
                    <li
                      className="navigation__directory-error"
                      role="none"
                      style={{ '--tree-depth': item.depth + 1 } as React.CSSProperties}
                    >
                      <span>{directory.error?.message}</span>
                      <button type="button" onClick={() => onLoadDirectory(item.node.path, true)}>
                        다시 시도
                      </button>
                    </li>
                  )}
              </Fragment>
            )
          })}
        </ul>
      )}
    </section>
  )
}

function InlineCreate({
  parentPath,
  onSubmit,
  onCancel,
  error,
}: {
  parentPath: string
  onSubmit: (event: FormEvent<HTMLFormElement>) => void
  onCancel: () => void
  error: string
}) {
  const input = useRef<HTMLInputElement>(null)
  useEffect(() => {
    input.current?.focus()
  }, [])
  return (
    <form
      className="navigation__inline-create"
      onSubmit={onSubmit}
      onClick={(event) => event.stopPropagation()}
    >
      <label htmlFor="document-name">
        <span>{parentPath ? `${parentPath}/` : 'Vault /'}</span>
        <strong>새 문서 파일명</strong>
      </label>
      <div>
        <input
          ref={input}
          id="document-name"
          name="document-name"
          type="text"
          maxLength={255}
          autoComplete="off"
          spellCheck={false}
          placeholder="새 문서"
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              event.stopPropagation()
              event.preventDefault()
              onCancel()
            }
          }}
        />
        <button type="submit" aria-label="새 문서 생성">
          ✓
        </button>
        <button type="button" aria-label="새 문서 취소" onClick={onCancel}>
          ×
        </button>
      </div>
      {error && <p role="alert">{error}</p>}
    </form>
  )
}

function FolderIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M2.5 5.2c0-.8.6-1.4 1.4-1.4h4l1.7 1.8h6.5c.8 0 1.4.6 1.4 1.4v7.8c0 .8-.6 1.4-1.4 1.4H3.9c-.8 0-1.4-.6-1.4-1.4V5.2Z" />
    </svg>
  )
}

function FileIcon() {
  return (
    <svg viewBox="0 0 20 20" aria-hidden="true">
      <path d="M5 2.8h6.2l3.8 3.8v10.6H5z" />
      <path d="M11 2.8v4h4M7.5 10h5M7.5 12.7h5" />
    </svg>
  )
}
