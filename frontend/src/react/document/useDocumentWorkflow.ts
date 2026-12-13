import { useCallback, useEffect, useRef, useState, type MutableRefObject } from 'react'

import type { BrowserDraft, MarkdownDocument } from '@/models/markdown'
import { getBrowserDraftRepository } from '@/services/draftRepository'
import { MarkdownClientError } from '@/services/markdownClient'

import {
  describeError,
  initialDocumentState,
  isDirty as isDocumentDirty,
  type DocumentState,
} from './document'
import type { WorkspaceAccess } from '../session/webSession'

const BACKUP_DELAY_MS = 300
let draftWrites: Promise<void> = Promise.resolve()

function enqueueDraftWrite(operation: () => Promise<void>) {
  const write = draftWrites.then(operation)
  draftWrites = write.catch(() => undefined)
  return write
}

export function useDocumentWorkflow(
  access: WorkspaceAccess,
  path: string,
  onDirtyChange: (dirty: boolean) => void,
  composingRef: MutableRefObject<boolean>,
) {
  const { canEdit, draftNamespace, markdownClient } = access
  const [state, setState] = useState<DocumentState>(initialDocumentState)
  const [reloadKey, setReloadKey] = useState(0)
  const stateRef = useRef(state)
  const onDirtyChangeRef = useRef(onDirtyChange)
  const generation = useRef(0)
  const activeSave = useRef<symbol | null>(null)
  stateRef.current = state
  onDirtyChangeRef.current = onDirtyChange
  const dirty = isDocumentDirty(state)

  useEffect(() => onDirtyChange(dirty), [dirty, onDirtyChange])

  const persistDraft = useCallback(
    (document: MarkdownDocument, content: string, baseHash = document.hash) => {
      const repository = getBrowserDraftRepository(draftNamespace)
      if (!repository) return Promise.reject(new Error('IndexedDB is unavailable'))
      if (content === document.content) {
        return enqueueDraftWrite(() => repository.remove(document.path))
      }
      const draft: BrowserDraft = {
        path: document.path,
        baseHash,
        content,
        updatedAt: new Date().toISOString(),
      }
      return enqueueDraftWrite(() => repository.put(draft))
    },
    [draftNamespace],
  )

  const onEditorDraftChange = useCallback(
    (documentPath: string, draft: string) => {
      const current = stateRef.current
      const currentDocument = current.document
      if (currentDocument && currentDocument.path === documentPath) {
        const reverted = draft === currentDocument.content
        onDirtyChangeRef.current(!reverted)
        if (reverted && isDocumentDirty(current)) {
          void persistDraft(currentDocument, draft).catch(() => {
            setState((value) =>
              value.document === currentDocument ? { ...value, backup: 'error' } : value,
            )
          })
        }
      }
      setState((value) => {
        if (!value.document || value.document.path !== documentPath) return value
        const sameAsServer = draft === value.document.content
        return {
          ...value,
          draft,
          savePhase:
            value.savePhase === 'saving'
              ? 'saving'
              : sameAsServer
                ? 'clean'
                : value.savePhase === 'conflict'
                  ? 'conflict'
                  : 'dirty',
          draftBaseHash: sameAsServer ? value.document.hash : value.draftBaseHash,
          backup: sameAsServer ? 'idle' : value.backup,
          saveError: sameAsServer ? null : value.saveError,
        }
      })
    },
    [persistDraft],
  )

  useEffect(() => {
    const requestGeneration = ++generation.current
    const controller = new AbortController()
    activeSave.current = null
    setState(initialDocumentState('loading'))
    void (async () => {
      try {
        await draftWrites
        const document = await markdownClient.readFile(path, controller.signal)
        if (requestGeneration !== generation.current) return
        let recoveredDraft: BrowserDraft | null = null
        let backup: DocumentState['backup'] = 'idle'
        const repository = canEdit ? getBrowserDraftRepository(draftNamespace) : undefined
        if (repository) {
          try {
            const stored = await repository.get(path)
            if (requestGeneration !== generation.current) return
            if (stored?.content === document.content) {
              await enqueueDraftWrite(() => repository.remove(path))
            } else if (stored) {
              recoveredDraft = stored
              backup = 'saved'
            }
          } catch {
            backup = 'error'
          }
        }
        if (requestGeneration !== generation.current) return
        setState({
          phase: 'loaded',
          document,
          error: null,
          draft: document.content,
          draftBaseHash: document.hash,
          savePhase: 'clean',
          saveError: null,
          recoveredDraft,
          recoveryConflict: recoveredDraft !== null && recoveredDraft.baseHash !== document.hash,
          backup,
        })
      } catch (error) {
        if (requestGeneration !== generation.current || controller.signal.aborted) return
        setState({ ...initialDocumentState('error'), error: describeError(error) })
      }
    })()

    return () => {
      controller.abort()
      if (requestGeneration === generation.current) generation.current += 1
      const current = stateRef.current
      if (current.document && isDocumentDirty(current)) {
        void persistDraft(
          current.document,
          current.draft,
          current.draftBaseHash ?? current.document.hash,
        ).catch(() => undefined)
      }
    }
  }, [path, reloadKey, persistDraft, canEdit, draftNamespace, markdownClient])

  useEffect(() => {
    if (!state.document || !dirty) return
    setState((current) =>
      current.document === state.document ? { ...current, backup: 'pending' } : current,
    )
    const document = state.document
    const draft = state.draft
    const baseHash = state.draftBaseHash ?? document.hash
    const timer = window.setTimeout(() => {
      void persistDraft(document, draft, baseHash).then(
        () =>
          setState((current) =>
            current.document?.path === document.path && current.draft === draft
              ? { ...current, backup: 'saved' }
              : current,
          ),
        () =>
          setState((current) =>
            current.document?.path === document.path && current.draft === draft
              ? { ...current, backup: 'error' }
              : current,
          ),
      )
    }, BACKUP_DELAY_MS)
    return () => window.clearTimeout(timer)
  }, [state.document, state.draft, state.draftBaseHash, dirty, persistDraft])

  const saveDocument = useCallback(async () => {
    const current = stateRef.current
    if (
      !canEdit ||
      !current.document ||
      !isDocumentDirty(current) ||
      activeSave.current !== null ||
      composingRef.current ||
      current.savePhase === 'conflict'
    )
      return
    const document = current.document
    const content = current.draft
    const requestGeneration = generation.current
    const saveToken = Symbol()
    activeSave.current = saveToken
    setState((value) => ({ ...value, savePhase: 'saving', saveError: null }))
    try {
      const saved = await markdownClient.updateFile(document.path, content, document.hash)
      if (
        requestGeneration !== generation.current ||
        stateRef.current.document?.path !== document.path
      )
        return
      setState((value) => {
        const changedDuringSave = value.draft !== content
        return {
          ...value,
          document: saved,
          draftBaseHash: saved.hash,
          draft: changedDuringSave ? value.draft : saved.content,
          savePhase: changedDuringSave ? 'dirty' : 'clean',
          backup: changedDuringSave ? 'pending' : 'idle',
          saveError: null,
          recoveryConflict: false,
        }
      })
      onDirtyChangeRef.current(stateRef.current.draft !== saved.content)
      void persistDraft(
        saved,
        stateRef.current.draft === content ? saved.content : stateRef.current.draft,
        saved.hash,
      ).catch(() => {
        setState((value) =>
          value.document?.path === saved.path ? { ...value, backup: 'error' } : value,
        )
      })
    } catch (error) {
      if (
        requestGeneration !== generation.current ||
        stateRef.current.document?.path !== document.path
      )
        return
      const saveError = describeError(error)
      setState((value) => ({
        ...value,
        savePhase: saveError.code === 'write_conflict' ? 'conflict' : 'error',
        saveError,
        backup: 'pending',
      }))
      void persistDraft(
        document,
        stateRef.current.draft,
        stateRef.current.draftBaseHash ?? document.hash,
      ).then(
        () =>
          setState((value) =>
            value.document === document && isDocumentDirty(value)
              ? { ...value, backup: 'saved' }
              : value,
          ),
        () =>
          setState((value) =>
            value.document === document ? { ...value, backup: 'error' } : value,
          ),
      )
    } finally {
      if (activeSave.current === saveToken) activeSave.current = null
    }
  }, [canEdit, markdownClient, persistDraft, composingRef])

  useEffect(() => {
    if (!canEdit) return
    const handleSaveShortcut = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.key.toLowerCase() !== 's') return
      event.preventDefault()
      if (!composingRef.current) void saveDocument()
    }
    const handleBeforeUnload = (event: BeforeUnloadEvent) => {
      const current = stateRef.current
      if (!isDocumentDirty(current) || !current.document) return
      void persistDraft(
        current.document,
        current.draft,
        current.draftBaseHash ?? current.document.hash,
      ).catch(() => undefined)
      event.preventDefault()
      event.returnValue = ''
    }
    const handleVisibilityChange = () => {
      if (document.visibilityState !== 'hidden') return
      const current = stateRef.current
      if (!current.document || !isDocumentDirty(current)) return
      void persistDraft(
        current.document,
        current.draft,
        current.draftBaseHash ?? current.document.hash,
      ).catch(() => undefined)
    }
    window.addEventListener('keydown', handleSaveShortcut)
    window.addEventListener('beforeunload', handleBeforeUnload)
    document.addEventListener('visibilitychange', handleVisibilityChange)
    return () => {
      window.removeEventListener('keydown', handleSaveShortcut)
      window.removeEventListener('beforeunload', handleBeforeUnload)
      document.removeEventListener('visibilitychange', handleVisibilityChange)
    }
  }, [canEdit, composingRef, persistDraft, saveDocument])

  const resumeRecoveredDraft = () => {
    if (!state.recoveredDraft || !state.document) return
    const recovered = state.recoveredDraft
    const currentDocument = state.document
    const conflict = recovered.baseHash !== currentDocument.hash
    setState((current) => ({
      ...current,
      draft: recovered.content,
      draftBaseHash: recovered.baseHash,
      recoveredDraft: null,
      recoveryConflict: conflict,
      savePhase: conflict
        ? 'conflict'
        : recovered.content === current.document?.content
          ? 'clean'
          : 'dirty',
      saveError: conflict
        ? new MarkdownClientError(
            'draft_conflict',
            '브라우저 초안의 기준 hash와 서버 문서가 다릅니다.',
            409,
            currentDocument.hash,
          )
        : null,
    }))
  }

  const discardRecoveredDraft = async () => {
    const recovered = state.recoveredDraft
    if (!recovered || !window.confirm('브라우저에 보관된 초안을 영구적으로 삭제하시겠습니까?'))
      return
    try {
      const repository = getBrowserDraftRepository(draftNamespace)
      if (repository) await enqueueDraftWrite(() => repository.remove(recovered.path))
      setState((current) =>
        current.recoveredDraft === recovered
          ? { ...current, recoveredDraft: null, recoveryConflict: false, backup: 'idle' }
          : current,
      )
    } catch {
      setState((current) => ({ ...current, backup: 'error' }))
    }
  }

  const discardAndReload = async () => {
    if (!state.document || !window.confirm('현재 초안을 버리고 서버 버전을 다시 불러오시겠습니까?'))
      return
    const currentDocument = state.document
    const requestGeneration = generation.current
    setState(initialDocumentState())
    try {
      const repository = getBrowserDraftRepository(draftNamespace)
      if (repository) await enqueueDraftWrite(() => repository.remove(currentDocument.path))
      if (requestGeneration === generation.current) setReloadKey((value) => value + 1)
    } catch {
      if (requestGeneration === generation.current) setState({ ...state, backup: 'error' })
    }
  }

  return {
    state,
    dirty,
    setReloadKey,
    saveDocument,
    onEditorDraftChange,
    resumeRecoveredDraft,
    discardRecoveredDraft,
    discardAndReload,
  }
}
