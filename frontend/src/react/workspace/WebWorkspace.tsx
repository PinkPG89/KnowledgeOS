import type { FormEvent } from 'react'

import { useWebSession } from '../session/useWebSession'
import Workspace from './Workspace'

export default function WebWorkspace() {
  const { session, access, checking, pending, error, login, logout } = useWebSession()

  async function submitLogin(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    const form = event.currentTarget
    const data = new FormData(form)
    await login(String(data.get('account') ?? ''), String(data.get('token') ?? ''))
    form.reset()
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

  return (
    <main className="workspace-sign-in">
      <h1>KnowledgeOS</h1>
      {checking ? (
        <p role="status">로그인 상태를 확인하는 중입니다.</p>
      ) : (
        <form onSubmit={(event) => void submitLogin(event)} aria-label="로그인">
          <label>
            계정
            <input name="account" autoComplete="username" required maxLength={64} />
          </label>
          <label>
            비밀번호 또는 로그인 키
            <input
              name="token"
              type="password"
              autoComplete="current-password"
              required
              pattern="[0-9a-f]{64}"
              title="소문자 16진수 64자리"
            />
          </label>
          <button type="submit" disabled={pending}>
            {pending ? '로그인 중…' : '로그인'}
          </button>
        </form>
      )}
      {error && <p role="alert">{error}</p>}
    </main>
  )
}
