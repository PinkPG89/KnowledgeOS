import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
} from 'react'

import type { TreeDirectoryState, TreeNode } from '@/models/tree'
import { buildVisibleTreeItems, resolveDocumentCreateParent } from '@/models/treeView'
import { MarkdownClientError } from '@/services/markdownClient'
import { isMarkdownPath } from '@/utils/canonicalPath'

import type { WorkspaceAccess } from '../session/webSession'
import type { FileTreePanelProps } from './FileTreePanel'

type DirectoryMap = Record<string, TreeDirectoryState>
type NodeMap = Record<string, TreeNode>
const ROOT_DIRECTORY_PATH = ''

const initialRoot: TreeDirectoryState = {
  childPaths: [],
  loadStatus: 'idle',
  expanded: true,
  error: null,
}

export function useNavigationTree(
  access: WorkspaceAccess,
  activePath: string | null,
  onOpen: (path: string) => void,
): FileTreePanelProps {
  const [nodes, setNodes] = useState<NodeMap>({})
  const [directories, setDirectories] = useState<DirectoryMap>({
    [ROOT_DIRECTORY_PATH]: initialRoot,
  })
  const [selectedPath, setSelectedPath] = useState<string | null>(null)
  const [focusedPath, setFocusedPath] = useState<string | null>(null)
  const [createParent, setCreateParent] = useState<string | null>(null)
  const [createError, setCreateError] = useState('')
  const pendingLoads = useRef(new Map<string, Promise<boolean>>())
  const rowRefs = useRef(new Map<string, HTMLLIElement>())

  const loadDirectory = useCallback(
    async (path: string, force = false): Promise<boolean> => {
      const pending = pendingLoads.current.get(path)
      if (pending) return pending
      if (directories[path]?.loadStatus === 'loaded' && !force) return true

      setDirectories((current) => ({
        ...current,
        [path]: { ...(current[path] ?? initialRoot), loadStatus: 'loading', error: null },
      }))
      const request = Promise.resolve()
        .then(() => access.treeClient.listDirectory(path))
        .then((listing) => {
          const entries = [...listing.entries].sort((a, b) => {
            if (a.kind !== b.kind) return a.kind === 'directory' ? -1 : 1
            return compareCodePoints(a.name, b.name) || compareCodePoints(a.path, b.path)
          })
          setNodes((current) => ({
            ...current,
            ...Object.fromEntries(entries.map((node) => [node.path, node])),
          }))
          setDirectories((current) => {
            const next = { ...current }
            for (const entry of entries) {
              if (entry.kind === 'directory')
                next[entry.path] ??= {
                  childPaths: [],
                  loadStatus: 'idle',
                  expanded: false,
                  error: null,
                }
            }
            next[path] = {
              ...(next[path] ?? initialRoot),
              childPaths: entries.map(({ path: entryPath }) => entryPath),
              loadStatus: 'loaded',
              error: null,
            }
            return next
          })
          return true
        })
        .catch((error: unknown) => {
          const message =
            error instanceof Error ? error.message : '파일 트리를 불러오지 못했습니다.'
          setDirectories((current) => ({
            ...current,
            [path]: {
              ...(current[path] ?? initialRoot),
              loadStatus: 'error',
              error: { code: 'tree_load_failed', message, retryable: true },
            },
          }))
          return false
        })
        .finally(() => pendingLoads.current.delete(path))
      pendingLoads.current.set(path, request)
      return request
    },
    [access, directories],
  )

  useEffect(() => {
    void loadDirectory(ROOT_DIRECTORY_PATH)
  }, [loadDirectory])

  const visibleItems = useMemo(
    () => buildVisibleTreeItems(ROOT_DIRECTORY_PATH, nodes, directories),
    [nodes, directories],
  )
  const root = directories[ROOT_DIRECTORY_PATH] ?? initialRoot

  const toggleDirectory = async (path: string) => {
    const directory = directories[path]
    if (directory?.expanded) {
      setDirectories((current) => ({ ...current, [path]: { ...current[path]!, expanded: false } }))
      return
    }
    setDirectories((current) => ({
      ...current,
      [path]: { ...(current[path] ?? initialRoot), expanded: true },
    }))
    await loadDirectory(path)
  }

  const focusItem = (path: string | undefined) => {
    if (!path) return
    setFocusedPath(path)
    requestAnimationFrame(() => rowRefs.current.get(path)?.focus())
  }

  const activateItem = async (path: string) => {
    const node = nodes[path]
    if (!node) return
    setFocusedPath(path)
    if (node.kind === 'directory') {
      await toggleDirectory(path)
      return
    }
    setSelectedPath(path)
    onOpen(path)
  }

  const handleTreeKeyDown = async (event: KeyboardEvent<HTMLLIElement>, index: number) => {
    const item = visibleItems[index]
    if (!item) return
    let nextPath: string | undefined
    switch (event.key) {
      case 'ArrowDown':
        nextPath = visibleItems[Math.min(index + 1, visibleItems.length - 1)]?.node.path
        break
      case 'ArrowUp':
        nextPath = visibleItems[Math.max(index - 1, 0)]?.node.path
        break
      case 'Home':
        nextPath = visibleItems[0]?.node.path
        break
      case 'End':
        nextPath = visibleItems[visibleItems.length - 1]?.node.path
        break
      case 'ArrowRight':
        if (item.node.kind !== 'directory') return
        if (!directories[item.node.path]?.expanded) await toggleDirectory(item.node.path)
        else nextPath = directories[item.node.path]?.childPaths[0]
        break
      case 'ArrowLeft':
        if (item.node.kind === 'directory' && directories[item.node.path]?.expanded)
          await toggleDirectory(item.node.path)
        else if (item.parentPath !== ROOT_DIRECTORY_PATH) nextPath = item.parentPath
        break
      case 'Enter':
      case ' ':
        event.preventDefault()
        await activateItem(item.node.path)
        return
      default:
        return
    }
    event.preventDefault()
    focusItem(nextPath ?? item.node.path)
  }

  const beginCreate = async () => {
    if (!access.canEdit) return
    const selected = resolveDocumentCreateParent(
      focusedPath,
      selectedPath,
      nodes,
      ROOT_DIRECTORY_PATH,
    )
    const parent =
      !access.root || selected === access.root || selected.startsWith(`${access.root}/`)
        ? selected
        : access.root
    let ancestor = ''
    for (const segment of parent ? parent.split('/') : []) {
      ancestor = ancestor ? `${ancestor}/${segment}` : segment
      if (!(await loadDirectory(ancestor))) return
      const path = ancestor
      setDirectories((current) => ({
        ...current,
        [path]: { ...(current[path] ?? initialRoot), expanded: true },
      }))
    }
    setCreateError('')
    setCreateParent(parent)
  }

  const refresh = async () => {
    await loadDirectory(ROOT_DIRECTORY_PATH, true)
  }

  const createDocument = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    if (!access.canEdit || createParent === null) return
    const form = event.currentTarget
    const input = form.elements.namedItem('document-name')
    const raw = input instanceof HTMLInputElement ? input.value.trim() : ''
    if (!raw || raw.includes('/') || raw.includes('\\')) {
      setCreateError('파일명만 입력하세요. 숨김 파일과 경로 구분자는 사용할 수 없습니다.')
      return
    }
    const name = raw.toLowerCase().endsWith('.md') ? `${raw.slice(0, -3)}.md` : `${raw}.md`
    const path = createParent ? `${createParent}/${name}` : name
    if (!isMarkdownPath(path)) {
      setCreateError('올바른 Markdown 파일명을 입력하세요.')
      return
    }
    const submit = form.querySelector<HTMLButtonElement>('button[type="submit"]')
    if (submit) submit.disabled = true
    setCreateError('')
    try {
      const created = await access.markdownClient.createFile(path, '')
      setCreateParent(null)
      await loadDirectory(createParent, true)
      onOpen(created.path)
    } catch (error) {
      setCreateError(
        error instanceof MarkdownClientError ? error.message : '새 문서를 생성하지 못했습니다.',
      )
    } finally {
      if (submit?.isConnected) submit.disabled = false
    }
  }

  const registerRow = (path: string, element: HTMLLIElement | null) => {
    if (element) rowRefs.current.set(path, element)
    else rowRefs.current.delete(path)
  }

  const panelProps: FileTreePanelProps = {
    canEdit: access.canEdit,
    activePath,
    selectedPath,
    focusedPath,
    directories,
    root,
    visibleItems,
    createParent,
    createError,
    registerRow,
    onBeginCreate: () => void beginCreate(),
    onRefresh: () => void refresh(),
    onCreate: (event) => void createDocument(event),
    onCancelCreate: () => setCreateParent(null),
    onActivate: (path) => void activateItem(path),
    onFocus: setFocusedPath,
    onKeyDown: (event, index) => void handleTreeKeyDown(event, index),
    onLoadDirectory: (path, force) => void loadDirectory(path, force),
  }

  return panelProps
}

function compareCodePoints(left: string, right: string): number {
  const leftPoints = Array.from(left, (character) => character.codePointAt(0) ?? 0)
  const rightPoints = Array.from(right, (character) => character.codePointAt(0) ?? 0)
  const sharedLength = Math.min(leftPoints.length, rightPoints.length)
  for (let index = 0; index < sharedLength; index += 1) {
    const difference = leftPoints[index]! - rightPoints[index]!
    if (difference !== 0) return difference
  }
  return leftPoints.length - rightPoints.length
}
