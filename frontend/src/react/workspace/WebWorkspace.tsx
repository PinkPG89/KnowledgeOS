import { type FormEvent, useEffect, useState } from 'react'

import {
  AdminApiError,
  fetchInvitePreview,
  type InvitePreview,
  submitRegistration,
} from '@/services/adminClient'

import { useWebSession } from '../session/useWebSession'
import Workspace from './Workspace'

function readInviteFromUrl(): string {
  try {
    const params = new URLSearchParams(window.location.search)
    return params.get('invite')?.trim() ?? ''
  } catch {
    return ''
  }
}

function scrubInviteFromUrl(): void {
  try {
    const url = new URL(window.location.href)
    if (!url.searchParams.has('invite')) {
      return
    }
    url.searchParams.delete('invite')
    const query = url.searchParams.toString()
    const nextUrl = `${url.pathname}${query ? `?${query}` : ''}${url.hash}`
    window.history.replaceState(window.history.state, '', nextUrl)
  } catch {
    // Ignore history API restrictions in non-browser test hosts.
  }
}

export default function WebWorkspace() {
  const { session, access, authConfig, checking, pending, error, login, logout } = useWebSession()
  const [initialInvite] = useState(() => readInviteFromUrl())
  const [authView, setAuthView] = useState<'login' | 'register'>(() =>
    initialInvite ? 'register' : 'login',
  )
  const [loginAccount, setLoginAccount] = useState('')
  const [inviteToken, setInviteToken] = useState(initialInvite)
  const [invitePreview, setInvitePreview] = useState<InvitePreview | null>(null)
  const [inviteError, setInviteError] = useState('')
  const [regAccount, setRegAccount] = useState('')
  const [regDisplayName, setRegDisplayName] = useState('')
  const [regPassword, setRegPassword] = useState('')
  const [regConfirm, setRegConfirm] = useState('')
  const [regPending, setRegPending] = useState(false)
  const [regError, setRegError] = useState('')
  const [regNotice, setRegNotice] = useState('')

  useEffect(() => {
    if (initialInvite) {
      scrubInviteFromUrl()
    }
  }, [initialInvite])

  useEffect(() => {
    const trimmed = inviteToken.trim()
    if (authView !== 'register' || !trimmed) {
      setInvitePreview(null)
      setInviteError('')
      return
    }
    let active = true
    setInviteError('')
    void fetchInvitePreview(trimmed)
      .then((preview) => {
        if (!active) return
        setInvitePreview(preview)
        if (preview.suggested_user_id) {
          setRegAccount((prev) => prev || preview.suggested_user_id || '')
        }
        if (preview.display_name) {
          setRegDisplayName((prev) => prev || preview.display_name)
        }
      })
      .catch(() => {
        if (!active) return
        setInvitePreview(null)
        setInviteError('유효하지 않거나 만료된 초대 토큰입니다.')
      })
    return () => {
      active = false
    }
  }, [authView, inviteToken])

  async function submitLogin(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const form = event.currentTarget
    const data = new FormData(form)
    await login(String(data.get('account') ?? ''), String(data.get('token') ?? ''))
    form.reset()
  }

  async function handleRegister(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    setRegError('')
    setRegNotice('')
    if (regPassword !== regConfirm) {
      setRegError('비밀번호 확인이 일치하지 않습니다.')
      return
    }
    if (regPassword.length < 15) {
      setRegError('비밀번호는 15자 이상이어야 합니다.')
      return
    }
    const trimmedInvite = inviteToken.trim()
    if (!trimmedInvite && !authConfig.allow_self_registration) {
      setRegError('초대 토큰이 필요합니다. 관리자에게 1회용 초대 링크를 요청하세요.')
      return
    }
    setRegPending(true)
    try {
      const result = await submitRegistration({
        id: regAccount.trim(),
        password: regPassword,
        display_name: regDisplayName.trim() || undefined,
        invite_token: trimmedInvite || undefined,
      })
      setRegPassword('')
      setRegConfirm('')
      if (result.status === 'active') {
        setLoginAccount(result.id)
        setRegNotice(
          `계정 '${result.id}'이(가) 생성되었습니다. (${result.role}${result.root ? `, 폴더: ${result.root}` : ''}) 로그인하세요.`,
        )
        setAuthView('login')
      } else {
        setRegNotice(
          `계정 '${result.id}' 가입 신청이 접수되었습니다. 관리자가 승인하기 전까지 모든 문서 접근은 차단됩니다.`,
        )
      }
    } catch (err) {
      if (err instanceof AdminApiError) {
        switch (err.code) {
          case 'account_already_exists':
            setRegError('이미 사용 중인 계정 ID입니다.')
            break
          case 'invalid_invite':
            setRegError('초대 토큰이 유효하지 않거나 이미 사용되었습니다.')
            break
          case 'invalid_web_password':
            setRegError('비밀번호는 15자 이상, UTF-8 256바이트 이하의 단일 줄이어야 합니다.')
            break
          case 'web_access_denied':
            setRegError('초대 토큰 없는 가입 신청이 비활성화되어 있습니다.')
            break
          default:
            setRegError('회원가입을 처리할 수 없습니다. 입력값을 확인하세요.')
        }
      } else {
        setRegError('서버에 연결할 수 없습니다.')
      }
    } finally {
      setRegPending(false)
    }
  }

  if (session && access) {
    return (
      <Workspace
        key={session.id}
        account={session.id}
        access={access}
        onLogout={() => void logout()}
        logoutPending={pending}
        logoutError={error}
      />
    )
  }

  const showRegisterOption = authConfig.hosted_accounts || Boolean(initialInvite)

  return (
    <main className="workspace-sign-in">
      <h1>KnowledgeOS</h1>
      {showRegisterOption && !checking && (
        <div className="workspace-auth-tabs" role="tablist" aria-label="인증 방식">
          <button
            type="button"
            role="tab"
            aria-selected={authView === 'login'}
            onClick={() => setAuthView('login')}
          >
            로그인
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={authView === 'register'}
            onClick={() => setAuthView('register')}
          >
            초대 · 회원가입
          </button>
        </div>
      )}
      {checking ? (
        <p role="status">로그인 상태를 확인하는 중입니다.</p>
      ) : authView === 'login' ? (
        <form onSubmit={(event) => void submitLogin(event)} aria-label="로그인">
          <label>
            계정
            <input
              name="account"
              autoComplete="username"
              required
              maxLength={64}
              defaultValue={loginAccount}
            />
          </label>
          <label>
            비밀번호 또는 로그인 키
            <input
              name="token"
              type="password"
              autoComplete="current-password"
              required
              maxLength={256}
            />
          </label>
          <button type="submit" disabled={pending}>
            {pending ? '로그인 중…' : '로그인'}
          </button>
        </form>
      ) : (
        <form onSubmit={(event) => void handleRegister(event)} aria-label="회원가입">
          <label>
            초대 토큰 {authConfig.allow_self_registration ? '(선택)' : '(필수)'}
            <input
              name="invite_token"
              value={inviteToken}
              onChange={(e) => setInviteToken(e.target.value)}
              required={!authConfig.allow_self_registration}
              placeholder="관리자로부터 받은 64자리 초대 토큰"
            />
          </label>
          {invitePreview && (
            <div className="workspace-invite-preview" role="status">
              초대 확인됨 · 역할: <strong>{invitePreview.doc_role}</strong> · 폴더:{' '}
              <strong>
                {invitePreview.auto_create_user_folder
                  ? '개인 전용 폴더 자동 생성 (users/<id>)'
                  : invitePreview.scope_root || '전체 Vault'}
              </strong>
            </div>
          )}
          {inviteError && <p role="alert">{inviteError}</p>}
          <label>
            계정 ID
            <input
              name="reg_account"
              value={regAccount}
              onChange={(e) => setRegAccount(e.target.value)}
              required
              maxLength={64}
              pattern="[A-Za-z0-9_-]{1,64}"
              title="영문, 숫자, 하이픈(-), 밑줄(_) 1~64자"
            />
          </label>
          <label>
            표시명 (선택)
            <input
              name="display_name"
              value={regDisplayName}
              onChange={(e) => setRegDisplayName(e.target.value)}
              maxLength={128}
            />
          </label>
          <label>
            비밀번호 (15자 이상)
            <input
              name="password"
              type="password"
              autoComplete="new-password"
              value={regPassword}
              onChange={(e) => setRegPassword(e.target.value)}
              required
              minLength={15}
              maxLength={256}
            />
          </label>
          <label>
            비밀번호 확인
            <input
              name="password_confirm"
              type="password"
              autoComplete="new-password"
              value={regConfirm}
              onChange={(e) => setRegConfirm(e.target.value)}
              required
              minLength={15}
              maxLength={256}
            />
          </label>
          <button type="submit" disabled={regPending}>
            {regPending
              ? '등록 중…'
              : inviteToken.trim()
                ? '초대 수락 및 계정 생성'
                : '가입 신청 (관리자 승인 대기)'}
          </button>
        </form>
      )}
      {regNotice && (
        <p role="status" className="workspace-auth-notice">
          {regNotice}
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      {regError && <p role="alert">{regError}</p>}
    </main>
  )
}
