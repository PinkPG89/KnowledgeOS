import { act, useRef } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { BrowserDraft, MarkdownDocument } from '@/models/markdown'
import * as draftRepositoryModule from '@/services/draftRepository'
import type { DraftRepository } from '@/services/draftRepository'
import { searchClient } from '@/services/searchClient'
import { treeClient } from '@/services/treeClient'

import { useDocumentWorkflow } from '../document/useDocumentWorkflow'
import type { WorkspaceAccess } from '../session/webSession'

const HASH_V1 = `sha256:${'1'.repeat(64)}`
const HASH_V2 = `sha256:${'2'.repeat(64)}`
const HASH_V3 = `sha256:${'3'.repeat(64)}`

function createDeferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function makeDoc(path: string, content: string, hash: string): MarkdownDocument {
  return {
    path,
    content,
    hash,
    size: content.length,
    modifiedAt: '2026-12-19T00:00:00.000Z',
  }
}

function createFakeDraftRepo(initial: BrowserDraft[] = []) {
  const store = new Map<string, BrowserDraft>(initial.map((d) => [d.path, d]))
  const repo: DraftRepository = {
    get: vi.fn(async (path: string) => store.get(path) ?? null),
    put: vi.fn(async (draft: BrowserDraft) => {
      store.set(draft.path, draft)
    }),
    remove: vi.fn(async (path: string) => {
      store.delete(path)
    }),
  }
  return { repo, store }
}

function createAccess(overrides: Partial<WorkspaceAccess> = {}): WorkspaceAccess {
  return {
    canEdit: true,
    root: '',
    draftNamespace: 'workflow-test',
    markdownClient: {
      readFile: vi.fn(),
      updateFile: vi.fn(),
      createFile: vi.fn(),
    },
    treeClient,
    searchClient,
    ...overrides,
  }
}

describe('useDocumentWorkflow regression scenarios', () => {
  let container: HTMLDivElement
  let root: Root
  let latest: ReturnType<typeof useDocumentWorkflow>

  function mountWorkflow(access: WorkspaceAccess, path: string, onDirtyChange = vi.fn()) {
    function Harness(props: { access: WorkspaceAccess; path: string }) {
      const composingRef = useRef(false)
      latest = useDocumentWorkflow(props.access, props.path, onDirtyChange, composingRef)
      return null
    }

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    return {
      render: async (nextPath = path, nextAccess = access) => {
        await act(async () => {
          root.render(<Harness access={nextAccess} path={nextPath} />)
        })
      },
    }
  }

  async function flush() {
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
      await Promise.resolve()
    })
  }

  afterEach(async () => {
    if (root) await act(async () => root.unmount())
    container?.remove()
    vi.restoreAllMocks()
  })

  it('preserves edits made while a save request is in flight and rebases onto the saved hash', async () => {
    const { repo, store } = createFakeDraftRepo()
    vi.spyOn(draftRepositoryModule, 'getBrowserDraftRepository').mockReturnValue(repo)

    const saveV1 = createDeferred<MarkdownDocument>()
    const updateFile = vi
      .fn()
      .mockImplementationOnce(() => saveV1.promise)
      .mockResolvedValueOnce(makeDoc('notes/a.md', '# 제목\n1차\n2차', HASH_V3))
    const access = createAccess({
      markdownClient: {
        readFile: vi.fn().mockResolvedValue(makeDoc('notes/a.md', '# 제목\n원문', HASH_V1)),
        updateFile,
        createFile: vi.fn(),
      },
    })
    const onDirtyChange = vi.fn()
    const harness = mountWorkflow(access, 'notes/a.md', onDirtyChange)

    await harness.render()
    await flush()

    await act(async () => {
      latest.onEditorDraftChange('notes/a.md', '# 제목\n1차')
    })
    expect(latest.state.savePhase).toBe('dirty')

    // Start saving v1 without awaiting resolution yet.
    let firstSavePromise!: Promise<void>
    await act(async () => {
      firstSavePromise = latest.saveDocument()
    })
    expect(latest.state.savePhase).toBe('saving')

    // User keeps typing while v1 save is in flight.
    await act(async () => {
      latest.onEditorDraftChange('notes/a.md', '# 제목\n1차\n2차')
    })
    expect(latest.state.savePhase).toBe('saving')
    expect(latest.state.draft).toBe('# 제목\n1차\n2차')

    // First save resolves with HASH_V2.
    await act(async () => {
      saveV1.resolve(makeDoc('notes/a.md', '# 제목\n1차', HASH_V2))
      await firstSavePromise
    })
    await flush()

    expect(latest.state.document?.hash).toBe(HASH_V2)
    expect(latest.state.draft).toBe('# 제목\n1차\n2차')
    expect(latest.state.draftBaseHash).toBe(HASH_V2)
    expect(latest.state.savePhase).toBe('dirty')
    expect(latest.dirty).toBe(true)
    expect(onDirtyChange).toHaveBeenLastCalledWith(true)
    expect(store.get('notes/a.md')?.content).toBe('# 제목\n1차\n2차')
    expect(store.get('notes/a.md')?.baseHash).toBe(HASH_V2)

    // Saving again submits the newer edit against HASH_V2.
    await act(async () => {
      await latest.saveDocument()
    })
    await flush()

    expect(updateFile).toHaveBeenNthCalledWith(2, 'notes/a.md', '# 제목\n1차\n2차', HASH_V2)
    expect(latest.state.document?.hash).toBe(HASH_V3)
    expect(latest.state.savePhase).toBe('clean')
    expect(latest.dirty).toBe(false)
  })

  it('ignores late read and save responses after switching to another document', async () => {
    const { repo } = createFakeDraftRepo()
    vi.spyOn(draftRepositoryModule, 'getBrowserDraftRepository').mockReturnValue(repo)

    const slowReadA = createDeferred<MarkdownDocument>()
    const slowSaveB = createDeferred<MarkdownDocument>()
    const readFile = vi.fn((path: string) => {
      if (path === 'notes/a.md') return slowReadA.promise
      if (path === 'notes/b.md') return Promise.resolve(makeDoc('notes/b.md', '# B 문서', HASH_V2))
      return Promise.resolve(makeDoc('notes/c.md', '# C 문서', HASH_V3))
    })
    const updateFile = vi.fn(() => slowSaveB.promise)
    const access = createAccess({
      markdownClient: { readFile, updateFile, createFile: vi.fn() },
    })

    const harness = mountWorkflow(access, 'notes/a.md')
    await harness.render('notes/a.md')

    // Switch to B before A resolves.
    await harness.render('notes/b.md')
    await flush()
    expect(latest.state.document?.path).toBe('notes/b.md')
    expect(latest.state.draft).toBe('# B 문서')

    // Late response for A arrives and must be ignored.
    await act(async () => {
      slowReadA.resolve(makeDoc('notes/a.md', '# 늦게 온 A', HASH_V1))
    })
    await flush()
    expect(latest.state.document?.path).toBe('notes/b.md')
    expect(latest.state.draft).toBe('# B 문서')

    // Start saving B, then switch to C before B's save resolves.
    await act(async () => {
      latest.onEditorDraftChange('notes/b.md', '# B 수정본')
    })
    let saveBPromise!: Promise<void>
    await act(async () => {
      saveBPromise = latest.saveDocument()
    })
    await harness.render('notes/c.md')
    await flush()
    expect(latest.state.document?.path).toBe('notes/c.md')

    // Late save response for B must not overwrite C.
    await act(async () => {
      slowSaveB.resolve(makeDoc('notes/b.md', '# B 수정본', HASH_V3))
      await saveBPromise
    })
    await flush()
    expect(latest.state.document?.path).toBe('notes/c.md')
    expect(latest.state.draft).toBe('# C 문서')
    expect(latest.state.savePhase).toBe('clean')
  })

  it('isolates a recovery draft when server hash changed and blocks blind overwrite', async () => {
    const staleDraft: BrowserDraft = {
      path: 'notes/guide.md',
      baseHash: HASH_V1,
      content: '# 내 오프라인 초안',
      updatedAt: '2026-12-19T00:00:00.000Z',
    }
    const { repo } = createFakeDraftRepo([staleDraft])
    vi.spyOn(draftRepositoryModule, 'getBrowserDraftRepository').mockReturnValue(repo)

    const updateFile = vi.fn()
    const access = createAccess({
      markdownClient: {
        readFile: vi.fn().mockResolvedValue(makeDoc('notes/guide.md', '# 서버 최신 원문', HASH_V2)),
        updateFile,
        createFile: vi.fn(),
      },
    })

    const harness = mountWorkflow(access, 'notes/guide.md')
    await harness.render()
    await flush()

    // On load: server content stays active while stale draft is isolated in recoveredDraft.
    expect(latest.state.draft).toBe('# 서버 최신 원문')
    expect(latest.state.recoveredDraft).toEqual(staleDraft)
    expect(latest.state.recoveryConflict).toBe(true)
    expect(latest.state.savePhase).toBe('clean')

    // Resuming the stale draft enters conflict phase and blocks blind save.
    await act(async () => {
      latest.resumeRecoveredDraft()
    })
    expect(latest.state.draft).toBe('# 내 오프라인 초안')
    expect(latest.state.draftBaseHash).toBe(HASH_V1)
    expect(latest.state.recoveredDraft).toBeNull()
    expect(latest.state.recoveryConflict).toBe(true)
    expect(latest.state.savePhase).toBe('conflict')
    expect(latest.state.saveError?.code).toBe('draft_conflict')

    await act(async () => {
      await latest.saveDocument()
    })
    expect(updateFile).not.toHaveBeenCalled()
  })

  it('keeps state safe and reports backup error when draft deletion fails', async () => {
    const storedDraft: BrowserDraft = {
      path: 'notes/guide.md',
      baseHash: HASH_V1,
      content: '# 보관된 초안',
      updatedAt: '2026-12-19T00:00:00.000Z',
    }
    const { repo } = createFakeDraftRepo([storedDraft])
    vi.mocked(repo.remove).mockRejectedValue(new Error('IndexedDB remove failed'))
    vi.spyOn(draftRepositoryModule, 'getBrowserDraftRepository').mockReturnValue(repo)
    vi.spyOn(window, 'confirm').mockReturnValue(true)

    const readFile = vi.fn().mockResolvedValue(makeDoc('notes/guide.md', '# 원문', HASH_V1))
    const updateFile = vi.fn().mockResolvedValue(makeDoc('notes/guide.md', '# 저장됨', HASH_V2))
    const access = createAccess({
      markdownClient: { readFile, updateFile, createFile: vi.fn() },
    })

    const harness = mountWorkflow(access, 'notes/guide.md')
    await harness.render()
    await flush()

    // 1. Failing discardRecoveredDraft keeps recoveredDraft intact and flags backup error.
    await act(async () => {
      await latest.discardRecoveredDraft()
    })
    expect(latest.state.recoveredDraft).toEqual(storedDraft)
    expect(latest.state.backup).toBe('error')

    // 2. Failing discardAndReload restores the user's dirty draft and avoids wiping state.
    await act(async () => {
      latest.onEditorDraftChange('notes/guide.md', '# 작업 중 초안')
    })
    await act(async () => {
      await latest.discardAndReload()
    })
    expect(latest.state.phase).toBe('loaded')
    expect(latest.state.draft).toBe('# 작업 중 초안')
    expect(latest.state.backup).toBe('error')
    expect(readFile).toHaveBeenCalledTimes(1)

    // 3. Failing post-save draft cleanup keeps saved server state clean while reporting backup error.
    await act(async () => {
      await latest.saveDocument()
    })
    await flush()
    expect(latest.state.document?.hash).toBe(HASH_V2)
    expect(latest.state.savePhase).toBe('clean')
    expect(latest.state.backup).toBe('error')
  })
})
