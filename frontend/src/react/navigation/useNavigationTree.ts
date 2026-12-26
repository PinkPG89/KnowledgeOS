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
import type { TrashEntryItem } from '@/services/vaultOpsClient'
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
  const [createKind, setCreateKind] = useState<'file' | 'folder'>('file')
  const [createError, setCreateError] = useState('')
  const [moveSourcePath, setMoveSourcePath] = useState<string | null>(null)
  const [moveTargetInput, setMoveTargetInput] = useState('')
  const [organizeNotice, setOrganizeNotice] = useState('')
  const [organizeError, setOrganizeError] = useState('')
  const [organizeBusy, setOrganizeBusy] = useState(false)
  const [trashOpen, setTrashOpen] = useState(false)
  const [trashEntries, setTrashEntries] = useState<TrashEntryItem[]>([])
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

  const beginCreateWithKind = async (kind: 'file' | 'folder') => {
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
    setMoveSourcePath(null)
    setCreateError('')
    setCreateKind(kind)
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
    if (!raw || raw.includes('/') || raw.includes('\\') || raw.startsWith('.')) {
      setCreateError(
        createKind === 'folder'
          ? '폴더명만 입력하세요. 숨김 폴더와 경로 구분자는 사용할 수 없습니다.'
          : '파일명만 입력하세요. 숨김 파일과 경로 구분자는 사용할 수 없습니다.',
      )
      return
    }

    if (createKind === 'folder') {
      if (!access.vaultOpsClient) return
      const folderPath = createParent ? `${createParent}/${raw}` : raw
      const submit = form.querySelector<HTMLButtonElement>('button[type="submit"]')
      if (submit) submit.disabled = true
      setCreateError('')
      try {
        const createdPath = await access.vaultOpsClient.createDirectory(folderPath)
        setCreateParent(null)
        setOrganizeNotice(`새 폴더를 만들었습니다: ${createdPath}`)
        await loadDirectory(createParent, true)
      } catch (error) {
        setCreateError(error instanceof Error ? error.message : '새 폴더를 생성하지 못했습니다.')
      } finally {
        if (submit?.isConnected) submit.disabled = false
      }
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

  const actionableTarget = focusedPath ?? selectedPath ?? activePath
  const actionableFile =
    (activePath && (!focusedPath || nodes[focusedPath]?.kind === 'file')
      ? (focusedPath ?? activePath)
      : selectedPath) ?? null

  const beginMove = () => {
    if (!access.canEdit || !access.vaultOpsClient || !actionableTarget) return
    setCreateParent(null)
    setOrganizeError('')
    setOrganizeNotice('')
    setMoveSourcePath(actionableTarget)
    setMoveTargetInput(actionableTarget)
  }

  const submitMove = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    if (!access.canEdit || !access.vaultOpsClient || !moveSourcePath) return
    const trimmed = moveTargetInput.trim()
    if (!trimmed || trimmed === moveSourcePath) {
      setOrganizeError('변경할 새 경로를 입력하세요.')
      return
    }
    const sourceIsFile = moveSourcePath.endsWith('.md')
    const targetPath =
      sourceIsFile && !trimmed.toLowerCase().endsWith('.md') ? `${trimmed}.md` : trimmed

    setOrganizeBusy(true)
    setOrganizeError('')
    try {
      const moved = await access.vaultOpsClient.moveEntry(moveSourcePath, targetPath)
      const rewrites = moved.updated_links.reduce((acc, item) => acc + item.rewrites, 0)
      setMoveSourcePath(null)
      setOrganizeNotice(
        rewrites > 0
          ? `'${moved.from}' → '${moved.to}' 이동 완료 (링크 ${rewrites}건 자동 갱신)`
          : `'${moved.from}' → '${moved.to}' 이동 완료`,
      )
      const oldParent = parentOf(moved.from)
      const newParent = parentOf(moved.to)
      await loadDirectory(ROOT_DIRECTORY_PATH, true)
      if (oldParent) await loadDirectory(oldParent, true)
      if (newParent && newParent !== oldParent) await loadDirectory(newParent, true)
      if (moved.kind === 'file') {
        setSelectedPath(moved.to)
        onOpen(moved.to)
      }
    } catch (error) {
      setOrganizeError(
        error instanceof Error ? error.message : '이동 또는 이름 변경에 실패했습니다.',
      )
    } finally {
      setOrganizeBusy(false)
    }
  }

  const toggleTrash = async () => {
    if (!access.vaultOpsClient) return
    const nextOpen = !trashOpen
    setTrashOpen(nextOpen)
    setOrganizeError('')
    if (nextOpen) {
      setOrganizeBusy(true)
      try {
        const list = await access.vaultOpsClient.listTrash()
        setTrashEntries(list)
      } catch (error) {
        setOrganizeError(
          error instanceof Error ? error.message : '휴지통 목록을 불러오지 못했습니다.',
        )
      } finally {
        setOrganizeBusy(false)
      }
    }
  }

  const trashSelectedFile = async () => {
    if (!access.canEdit || !access.vaultOpsClient || !actionableFile) return
    setOrganizeBusy(true)
    setOrganizeError('')
    try {
      const result = await access.vaultOpsClient.trashFile(actionableFile)
      setOrganizeNotice(`'${result.path}' 문서를 휴지통으로 이동했습니다.`)
      const parent = parentOf(result.path)
      await loadDirectory(parent, true)
      if (trashOpen) {
        const list = await access.vaultOpsClient.listTrash()
        setTrashEntries(list)
      }
    } catch (error) {
      setOrganizeError(
        error instanceof Error ? error.message : '문서를 휴지통으로 이동하지 못했습니다.',
      )
    } finally {
      setOrganizeBusy(false)
    }
  }

  const restoreTrashItem = async (trashedPath: string) => {
    if (!access.canEdit || !access.vaultOpsClient) return
    setOrganizeBusy(true)
    setOrganizeError('')
    try {
      const restored = await access.vaultOpsClient.restoreTrash(trashedPath)
      setOrganizeNotice(`'${restored.restored_path}' 문서를 복원했습니다.`)
      const list = await access.vaultOpsClient.listTrash()
      setTrashEntries(list)
      const parent = parentOf(restored.restored_path)
      await loadDirectory(ROOT_DIRECTORY_PATH, true)
      if (parent) await loadDirectory(parent, true)
      onOpen(restored.restored_path)
    } catch (error) {
      setOrganizeError(error instanceof Error ? error.message : '휴지통 복원에 실패했습니다.')
    } finally {
      setOrganizeBusy(false)
    }
  }

  const registerRow = (path: string, element: HTMLLIElement | null) => {
    if (element) rowRefs.current.set(path, element)
    else rowRefs.current.delete(path)
  }

  const panelProps: FileTreePanelProps = {
    canEdit: access.canEdit,
    hasVaultOps: Boolean(access.vaultOpsClient),
    activePath,
    selectedPath,
    focusedPath,
    actionableTarget,
    actionableFile,
    directories,
    root,
    visibleItems,
    createParent,
    createKind,
    createError,
    moveSourcePath,
    moveTargetInput,
    organizeNotice,
    organizeError,
    organizeBusy,
    trashOpen,
    trashEntries,
    registerRow,
    onBeginCreate: () => void beginCreateWithKind('file'),
    onBeginCreateFolder: () => void beginCreateWithKind('folder'),
    onBeginMove: beginMove,
    onMoveTargetChange: setMoveTargetInput,
    onSubmitMove: (event) => void submitMove(event),
    onCancelMove: () => setMoveSourcePath(null),
    onToggleTrash: () => void toggleTrash(),
    onTrashSelectedFile: () => void trashSelectedFile(),
    onRestoreTrash: (trashedPath) => void restoreTrashItem(trashedPath),
    onDismissNotice: () => {
      setOrganizeNotice('')
      setOrganizeError('')
    },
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

function parentOf(path: string): string {
  const idx = path.lastIndexOf('/')
  return idx >= 0 ? path.slice(0, idx) : ROOT_DIRECTORY_PATH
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
