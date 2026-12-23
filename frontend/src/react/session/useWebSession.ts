import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

import { HttpAiDraftClient } from '@/services/aiDraftClient'
import { HttpMarkdownClient } from '@/services/markdownClient'
import { HttpObjectClient } from '@/services/objectClient'
import {
  getBrowserOfflineSyncStore,
  purgeBrowserOfflineSyncStore,
} from '@/services/offlineSyncStore'
import { HttpSearchClient } from '@/services/searchClient'
import { HttpSyncApiClient } from '@/services/syncClient'
import { HttpTreeClient } from '@/services/treeClient'

import type { WebSession, WorkspaceAccess } from './webSession'

const SESSION_URL = '/api/web/session'
const ACCOUNT_HEADER = 'X-KnowledgeOS-Account'
const SESSION_CHANGED = 'knowledgeos:web-session-changed'

function notifyOtherTabs() {
  try {
    localStorage.setItem(SESSION_CHANGED, crypto.randomUUID?.() ?? String(Date.now()))
  } catch {
    // Scoped requests still verify the account on the server when storage is unavailable.
  }
}

export function useWebSession() {
  const [session, setSession] = useState<WebSession | null>(null)
  const [checking, setChecking] = useState(true)
  const [pending, setPending] = useState(false)
  const [error, setError] = useState('')
  const probe = useRef<AbortController | null>(null)
  const sessionAction = useRef(false)

  const checkSession = useCallback(async (reset: boolean) => {
    if (sessionAction.current) return
    probe.current?.abort()
    const controller = new AbortController()
    probe.current = controller
    if (reset) {
      setSession(null)
      setChecking(true)
      setError('')
    }
    try {
      const response = await fetch(SESSION_URL, { cache: 'no-store', signal: controller.signal })
      if (controller.signal.aborted) return
      if (response.status === 401) {
        setSession(null)
      } else if (response.ok) {
        const result: WebSession = await response.json()
        if (!controller.signal.aborted) {
          setSession((current) =>
            current?.id === result.id &&
            current.role === result.role &&
            current.root === result.root
              ? current
              : result,
          )
        }
      } else {
        throw new Error('Session check failed')
      }
    } catch {
      if (reset && !controller.signal.aborted) setError('서버에 연결할 수 없습니다.')
    } finally {
      if (!controller.signal.aborted) setChecking(false)
    }
  }, [])

  useEffect(() => {
    void checkSession(true)
    const onStorage = (event: StorageEvent) => {
      if (event.key === SESSION_CHANGED) void checkSession(true)
    }
    const recheck = () => void checkSession(false)
    const timer = window.setInterval(recheck, 60_000)
    window.addEventListener('storage', onStorage)
    window.addEventListener('focus', recheck)
    window.addEventListener('pageshow', recheck)
    return () => {
      probe.current?.abort()
      window.clearInterval(timer)
      window.removeEventListener('storage', onStorage)
      window.removeEventListener('focus', recheck)
      window.removeEventListener('pageshow', recheck)
    }
  }, [checkSession])

  const access = useMemo<WorkspaceAccess | null>(() => {
    if (!session) return null
    const scopedFetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const headers = new Headers(init?.headers)
      headers.set(ACCOUNT_HEADER, session.id)
      const response = await fetch(input, { ...init, headers, cache: 'no-store' })
      if (response.status === 401) setSession((current) => (current === session ? null : current))
      return response
    }
    return {
      canEdit: session.role === 'editor',
      root: session.root,
      draftNamespace: session.id,
      markdownClient: new HttpMarkdownClient(scopedFetch),
      treeClient: new HttpTreeClient(scopedFetch),
      searchClient: new HttpSearchClient(scopedFetch),
      objectClient: new HttpObjectClient(scopedFetch),
      aiDraftClient: new HttpAiDraftClient(scopedFetch),
      syncClient: new HttpSyncApiClient(scopedFetch),
      offlineStore: getBrowserOfflineSyncStore(session.id, session.root),
    }
  }, [session])

  async function login(id: string, token: string) {
    if (sessionAction.current) return
    sessionAction.current = true
    probe.current?.abort()
    setPending(true)
    setError('')
    try {
      const response = await fetch(SESSION_URL, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ id, token }),
      })
      if (response.status === 401) {
        setError('계정과 비밀번호 또는 로그인 키를 확인하세요.')
      } else if (response.ok) {
        const result: WebSession = await response.json()
        setSession(result)
        notifyOtherTabs()
      } else {
        setError('로그인할 수 없습니다. 서버 설정을 확인하거나 다시 시도하세요.')
      }
    } catch {
      setError('서버에 연결할 수 없습니다.')
    } finally {
      sessionAction.current = false
      setPending(false)
    }
  }

  async function logout() {
    if (!session || sessionAction.current) return
    sessionAction.current = true
    probe.current?.abort()
    setPending(true)
    setError('')
    try {
      const offlineStore = getBrowserOfflineSyncStore(session.id, session.root)
      if (offlineStore) {
        const meta = await offlineStore.getMeta().catch(() => null)
        if (meta?.deviceId) {
          await fetch(`/api/sync/v1/devices/${encodeURIComponent(meta.deviceId)}`, {
            method: 'DELETE',
            headers: { [ACCOUNT_HEADER]: session.id },
          }).catch(() => undefined)
        }
        await purgeBrowserOfflineSyncStore(session.id, session.root).catch(() => undefined)
      }
      const response = await fetch(SESSION_URL, {
        method: 'DELETE',
        headers: { [ACCOUNT_HEADER]: session.id },
      })
      if (!response.ok && response.status !== 401) throw new Error('Sign-out failed')
      setSession(null)
      if (response.ok) notifyOtherTabs()
    } catch {
      setError('로그아웃에 실패했습니다. 연결을 확인하고 다시 시도하세요.')
    } finally {
      sessionAction.current = false
      setPending(false)
    }
  }

  return { session, access, checking, pending, error, login, logout }
}
