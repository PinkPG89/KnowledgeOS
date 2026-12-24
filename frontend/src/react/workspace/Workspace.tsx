import { lazy, Suspense, useCallback, useEffect, useState } from 'react'
import { Link, useBlocker, useLocation, useNavigate } from 'react-router'

import Navigation, { type NavigationMode } from '../navigation/Navigation'
import AdminPanel from '../admin/AdminPanel'
import PwaNotice from './PwaNotice'
import { documentUrl, readWorkspaceRoute } from '../route'
import type { WorkspaceAccess } from '../session/webSession'

const DocumentPane = lazy(() => import('../document/DocumentPane'))

function useOnlineStatus() {
  const [online, setOnline] = useState(() => navigator.onLine)

  useEffect(() => {
    const sync = () => setOnline(navigator.onLine)
    window.addEventListener('online', sync)
    window.addEventListener('offline', sync)
    sync()
    return () => {
      window.removeEventListener('online', sync)
      window.removeEventListener('offline', sync)
    }
  }, [])

  return online
}

interface WorkspaceProps {
  account: string
  access: WorkspaceAccess
  onLogout: () => void
  logoutPending: boolean
  logoutError: string
}

export default function Workspace({
  account,
  access,
  onLogout,
  logoutPending,
  logoutError,
}: WorkspaceProps) {
  const { pathname } = useLocation()
  const navigate = useNavigate()
  const route = readWorkspaceRoute(pathname)
  const activePath = route.kind === 'document' ? route.path : null
  const online = useOnlineStatus()
  const [dirty, setDirty] = useState(false)
  const [adminOpen, setAdminOpen] = useState(false)
  const [mode, setMode] = useState<NavigationMode>('files')
  const [navigationPath, setNavigationPath] = useState<string | null>(null)
  const navigationVisible = navigationPath === pathname || route.kind === 'workspace'
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) =>
      dirty && currentLocation.pathname !== nextLocation.pathname,
  )

  useEffect(() => {
    if (blocker.state !== 'blocked') return
    if (window.confirm('저장하지 않은 변경이 있습니다. 다른 문서로 이동하시겠습니까?')) {
      blocker.proceed()
    } else {
      blocker.reset()
    }
  }, [blocker])

  useEffect(() => {
    document.title = activePath
      ? `${activePath.slice(activePath.lastIndexOf('/') + 1)} · KnowledgeOS`
      : 'KnowledgeOS'
    if (!activePath) setDirty(false)
  }, [activePath])

  const openDocument = useCallback(
    (path: string) => {
      setAdminOpen(false)
      if (path === activePath) {
        setNavigationPath(null)
      } else {
        void navigate(documentUrl(path))
      }
    },
    [activePath, navigate],
  )

  return (
    <div className="workspace" data-mobile-navigation={navigationVisible}>
      <a className="skip-to-document" href="#workspace-document">
        문서 영역으로 이동
      </a>
      <header className="workspace-header">
        <Link to="/" className="workspace-brand" aria-label="KnowledgeOS 홈">
          <img src="/icons/knowledgeos.svg" alt="" width="30" height="30" />
          <span>KnowledgeOS</span>
        </Link>
        <div className="workspace-header-actions">
          {route.kind !== 'workspace' && (
            <button
              className="workspace-mobile-switch"
              type="button"
              aria-controls="workspace-navigation"
              aria-expanded={navigationVisible}
              onClick={() => setNavigationPath(navigationVisible ? null : pathname)}
            >
              {navigationVisible ? '문서로 돌아가기' : '파일 · 검색'}
            </button>
          )}
          <span className="workspace-connection" role="status" data-online={online}>
            <span aria-hidden="true" />
            {online ? '온라인' : '오프라인'}
          </span>
          <span className="workspace-account" title={account}>
            {account}
          </span>
          {access.isOpsAdmin && access.adminClient && (
            <button
              className="workspace-admin-toggle"
              type="button"
              aria-pressed={adminOpen}
              onClick={() => setAdminOpen((open) => !open)}
            >
              관리자
            </button>
          )}
          <button
            className="workspace-logout"
            type="button"
            disabled={logoutPending}
            onClick={onLogout}
          >
            로그아웃
          </button>
        </div>
      </header>
      {logoutError && (
        <p role="alert" className="workspace-auth-error">
          {logoutError}
        </p>
      )}

      <div className="workspace-body">
        <aside id="workspace-navigation" className="workspace-navigation" aria-label="파일 및 검색">
          <Navigation
            access={access}
            activePath={activePath}
            online={online}
            onOpen={openDocument}
            mode={mode}
            onModeChange={setMode}
          />
        </aside>
        <main id="workspace-document" className="workspace-document" tabIndex={-1}>
          {adminOpen && access.isOpsAdmin && access.adminClient ? (
            <AdminPanel
              client={access.adminClient}
              currentAccount={account}
              onClose={() => setAdminOpen(false)}
            />
          ) : route.kind === 'not-found' ? (
            <div className="workspace-empty">
              <h1>문서를 찾을 수 없습니다</h1>
              <Link to="/">파일 목록으로 돌아가기</Link>
            </div>
          ) : activePath ? (
            <Suspense
              fallback={
                <p className="workspace-empty" role="status">
                  문서를 불러오는 중입니다.
                </p>
              }
            >
              <DocumentPane
                path={activePath}
                onDirtyChange={setDirty}
                onOpen={openDocument}
                access={access}
              />
            </Suspense>
          ) : (
            <div className="workspace-empty">
              <h1>문서를 선택하세요</h1>
              <p>
                {access.canEdit
                  ? '파일 목록에서 Markdown 문서를 열거나 새 문서를 만드세요.'
                  : '파일 목록에서 Markdown 문서를 여세요.'}
              </p>
            </div>
          )}
        </main>
      </div>

      <PwaNotice dirty={dirty} />
    </div>
  )
}
