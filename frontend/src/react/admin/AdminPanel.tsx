import { type FormEvent, useCallback, useEffect, useState } from 'react'

import {
  type AdminClient,
  AdminApiError,
  type AuditEventRecord,
  type CreateInviteResult,
  type DocRole,
  type HostedUser,
  type InviteRecord,
} from '@/services/adminClient'

import './admin.css'

interface AdminPanelProps {
  client: AdminClient
  currentAccount: string
  onClose: () => void
}

type AdminSection = 'users' | 'invites' | 'audit'

interface UserDraft {
  doc_role: DocRole
  scope_root: string
  auto_create_user_folder: boolean
}

function statusLabel(status: HostedUser['status']): string {
  switch (status) {
    case 'active':
      return '활성'
    case 'pending_approval':
      return '승인 대기'
    case 'disabled':
      return '비활성'
  }
}

function inviteStatusLabel(status: string): string {
  switch (status) {
    case 'active':
      return '유효'
    case 'consumed':
      return '사용됨'
    case 'revoked':
      return '폐기됨'
    case 'expired':
      return '만료됨'
    default:
      return status
  }
}

function formatError(err: unknown, fallback: string): string {
  if (err instanceof AdminApiError) {
    switch (err.code) {
      case 'last_admin_protected':
        return '마지막 활성 운영 관리자는 비활성화하거나 강등할 수 없습니다.'
      case 'web_access_denied':
        return '운영 관리자 권한이 필요합니다.'
      default:
        return `${fallback} (${err.code})`
    }
  }
  return fallback
}

export default function AdminPanel({ client, currentAccount, onClose }: AdminPanelProps) {
  const [section, setSection] = useState<AdminSection>('users')
  const [users, setUsers] = useState<HostedUser[]>([])
  const [drafts, setDrafts] = useState<Record<string, UserDraft>>({})
  const [invites, setInvites] = useState<InviteRecord[]>([])
  const [auditEvents, setAuditEvents] = useState<AuditEventRecord[]>([])
  const [loading, setLoading] = useState(true)
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const [notice, setNotice] = useState('')
  const [error, setError] = useState('')

  // Invite form state
  const [suggestedId, setSuggestedId] = useState('')
  const [inviteDisplayName, setInviteDisplayName] = useState('')
  const [inviteRole, setInviteRole] = useState<DocRole>('editor')
  const [autoFolder, setAutoFolder] = useState(true)
  const [inviteScopeRoot, setInviteScopeRoot] = useState('')
  const [inviteHours, setInviteHours] = useState('48')
  const [createdInvite, setCreatedInvite] = useState<CreateInviteResult | null>(null)

  const refreshAll = useCallback(async () => {
    setLoading(true)
    setError('')
    try {
      const [userList, inviteList, eventList] = await Promise.all([
        client.listUsers(),
        client.listInvites(),
        client.listAuditEvents(50),
      ])
      setUsers(userList)
      setDrafts(
        Object.fromEntries(
          userList.map((user) => [
            user.id,
            {
              doc_role: user.doc_role,
              scope_root: user.scope_root,
              auto_create_user_folder: false,
            },
          ]),
        ),
      )
      setInvites(inviteList)
      setAuditEvents(eventList)
    } catch (err) {
      setError(formatError(err, '관리자 데이터를 불러오지 못했습니다.'))
    } finally {
      setLoading(false)
    }
  }, [client])

  useEffect(() => {
    void refreshAll()
  }, [refreshAll])

  function updateDraft(userId: string, patch: Partial<UserDraft>) {
    setDrafts((prev) => ({
      ...prev,
      [userId]: {
        doc_role: prev[userId]?.doc_role ?? 'reader',
        scope_root: prev[userId]?.scope_root ?? '',
        auto_create_user_folder: prev[userId]?.auto_create_user_folder ?? false,
        ...patch,
      },
    }))
  }

  async function saveUserPermissions(user: HostedUser) {
    const draft = drafts[user.id]
    if (!draft) return
    setBusyKey(`save:${user.id}`)
    setError('')
    setNotice('')
    try {
      await client.updateUser(user.id, {
        doc_role: draft.doc_role,
        scope_root: draft.auto_create_user_folder ? undefined : draft.scope_root,
        auto_create_user_folder: draft.auto_create_user_folder || undefined,
      })
      setNotice(`계정 '${user.id}'의 역할과 폴더 범위를 저장했습니다.`)
      await refreshAll()
    } catch (err) {
      setError(formatError(err, `계정 '${user.id}' 변경에 실패했습니다.`))
    } finally {
      setBusyKey(null)
    }
  }

  async function approveUser(user: HostedUser) {
    const draft = drafts[user.id]
    setBusyKey(`approve:${user.id}`)
    setError('')
    setNotice('')
    try {
      await client.updateUser(user.id, {
        status: 'active',
        doc_role: draft?.doc_role ?? 'reader',
        scope_root: draft?.auto_create_user_folder ? undefined : (draft?.scope_root ?? ''),
        auto_create_user_folder: draft?.auto_create_user_folder || undefined,
      })
      setNotice(`계정 '${user.id}'의 가입을 승인하고 권한을 부여했습니다.`)
      await refreshAll()
    } catch (err) {
      setError(formatError(err, `계정 '${user.id}' 승인에 실패했습니다.`))
    } finally {
      setBusyKey(null)
    }
  }

  async function toggleUserStatus(user: HostedUser) {
    const nextStatus = user.status === 'disabled' ? 'active' : 'disabled'
    if (
      nextStatus === 'disabled' &&
      !window.confirm(
        `계정 '${user.id}'을(를) 비활성화하면 기존 웹 세션, 동기화 기기, MCP 토큰이 즉시 폐기됩니다. 계속하시겠습니까?`,
      )
    ) {
      return
    }
    setBusyKey(`status:${user.id}`)
    setError('')
    setNotice('')
    try {
      const result = await client.updateUser(user.id, { status: nextStatus })
      if (nextStatus === 'disabled') {
        setNotice(
          `계정 '${user.id}'을(를) 비활성화했습니다. (폐기: 세션 ${result.revoked_sessions}건, 기기 ${result.revoked_sync_devices}건, MCP 토큰 ${result.revoked_api_tokens}건)`,
        )
      } else {
        setNotice(`계정 '${user.id}'을(를) 재활성화했습니다.`)
      }
      await refreshAll()
    } catch (err) {
      setError(formatError(err, `계정 '${user.id}' 상태 변경에 실패했습니다.`))
    } finally {
      setBusyKey(null)
    }
  }

  async function submitInvite(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    setBusyKey('create-invite')
    setError('')
    setNotice('')
    try {
      const parsedHours = Number.parseInt(inviteHours, 10)
      const result = await client.createInvite({
        suggested_user_id: suggestedId.trim() || undefined,
        display_name: inviteDisplayName.trim(),
        doc_role: inviteRole,
        scope_root: autoFolder ? '' : inviteScopeRoot.trim(),
        auto_create_user_folder: autoFolder,
        expires_in_hours: Number.isFinite(parsedHours) ? parsedHours : 48,
      })
      setCreatedInvite(result)
      setSuggestedId('')
      setInviteDisplayName('')
      setInviteScopeRoot('')
      setNotice('1회용 초대 링크를 발급했습니다. 지금 복사해 대상 사용자에게 전달하세요.')
      await refreshAll()
    } catch (err) {
      setError(formatError(err, '초대 링크 발급에 실패했습니다.'))
    } finally {
      setBusyKey(null)
    }
  }

  async function revokeInvite(inviteId: string) {
    setBusyKey(`revoke:${inviteId}`)
    setError('')
    setNotice('')
    try {
      await client.revokeInvite(inviteId)
      setNotice('초대 링크를 폐기했습니다.')
      await refreshAll()
    } catch (err) {
      setError(formatError(err, '초대 폐기에 실패했습니다.'))
    } finally {
      setBusyKey(null)
    }
  }

  async function copyInviteUrl(invitePath: string) {
    const fullUrl = `${window.location.origin}${invitePath}`
    try {
      await navigator.clipboard.writeText(fullUrl)
      setNotice('초대 링크를 클립보드에 복사했습니다.')
    } catch {
      setNotice(`초대 링크: ${fullUrl}`)
    }
  }

  return (
    <section className="admin-panel" aria-label="호스팅 계정 관리자">
      <header className="admin-panel__header">
        <div>
          <h1>계정 및 권한 관리</h1>
          <p className="admin-panel__subtitle">
            Tailscale 폐쇄망 호스팅 계정·초대 링크·감사 로그를 관리합니다. (현재 관리자:{' '}
            <strong>{currentAccount}</strong>)
          </p>
        </div>
        <div className="admin-panel__header-actions">
          <button type="button" onClick={() => void refreshAll()} disabled={loading}>
            새로고침
          </button>
          <button type="button" onClick={onClose}>
            문서로 돌아가기
          </button>
        </div>
      </header>

      <div className="admin-panel__tabs" role="tablist" aria-label="관리자 섹션">
        <button
          type="button"
          role="tab"
          aria-selected={section === 'users'}
          onClick={() => setSection('users')}
        >
          계정 ({users.length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'invites'}
          onClick={() => setSection('invites')}
        >
          초대 링크 ({invites.filter((i) => i.status === 'active').length})
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={section === 'audit'}
          onClick={() => setSection('audit')}
        >
          감사 이력 ({auditEvents.length})
        </button>
      </div>

      {notice && (
        <p role="status" className="admin-panel__notice">
          {notice}
        </p>
      )}
      {error && (
        <p role="alert" className="admin-panel__error">
          {error}
        </p>
      )}

      {loading && users.length === 0 ? <p role="status">관리자 정보를 불러오는 중입니다.</p> : null}

      {section === 'users' && (
        <div className="admin-panel__section">
          <table className="admin-table">
            <thead>
              <tr>
                <th>계정 ID</th>
                <th>상태</th>
                <th>플랫폼 역할</th>
                <th>문서 역할</th>
                <th>폴더 범위 (scope_root)</th>
                <th>작업</th>
              </tr>
            </thead>
            <tbody>
              {users.map((user) => {
                const draft = drafts[user.id] ?? {
                  doc_role: user.doc_role,
                  scope_root: user.scope_root,
                  auto_create_user_folder: false,
                }
                const isPending = user.status === 'pending_approval'
                const isDisabled = user.status === 'disabled'
                return (
                  <tr key={user.id}>
                    <td>
                      <strong>{user.id}</strong>
                      {user.display_name && user.display_name !== user.id ? (
                        <div className="admin-muted">{user.display_name}</div>
                      ) : null}
                    </td>
                    <td>
                      <span className={`admin-badge admin-badge--${user.status}`}>
                        {statusLabel(user.status)}
                      </span>
                    </td>
                    <td>{user.platform_role === 'ops_admin' ? '운영 관리자' : '일반 사용자'}</td>
                    <td>
                      <select
                        aria-label={`${user.id} 문서 역할`}
                        value={draft.doc_role}
                        onChange={(e) =>
                          updateDraft(user.id, { doc_role: e.target.value as DocRole })
                        }
                      >
                        <option value="reader">reader (읽기 전용)</option>
                        <option value="editor">editor (읽기·쓰기)</option>
                      </select>
                    </td>
                    <td>
                      <div className="admin-scope-editor">
                        <input
                          aria-label={`${user.id} 폴더 범위`}
                          value={
                            draft.auto_create_user_folder ? `users/${user.id}` : draft.scope_root
                          }
                          disabled={draft.auto_create_user_folder}
                          placeholder="전체 Vault (비움)"
                          onChange={(e) => updateDraft(user.id, { scope_root: e.target.value })}
                        />
                        <label className="admin-inline-check">
                          <input
                            type="checkbox"
                            checked={draft.auto_create_user_folder}
                            onChange={(e) =>
                              updateDraft(user.id, { auto_create_user_folder: e.target.checked })
                            }
                          />
                          개인 폴더(`users/{user.id}`) 자동 생성
                        </label>
                      </div>
                    </td>
                    <td>
                      <div className="admin-row-actions">
                        {isPending ? (
                          <button
                            type="button"
                            className="admin-btn-primary"
                            disabled={busyKey !== null}
                            onClick={() => void approveUser(user)}
                          >
                            승인
                          </button>
                        ) : (
                          <button
                            type="button"
                            disabled={busyKey !== null}
                            onClick={() => void saveUserPermissions(user)}
                          >
                            권한 저장
                          </button>
                        )}
                        <button
                          type="button"
                          className={isDisabled ? '' : 'admin-btn-danger'}
                          disabled={busyKey !== null}
                          onClick={() => void toggleUserStatus(user)}
                        >
                          {isDisabled ? '재활성화' : '비활성화'}
                        </button>
                      </div>
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      )}

      {section === 'invites' && (
        <div className="admin-panel__section">
          <form className="admin-invite-form" onSubmit={(e) => void submitInvite(e)}>
            <h2>새 1회용 초대 링크 발급</h2>
            <div className="admin-form-grid">
              <label>
                표시명 (선택)
                <input
                  value={inviteDisplayName}
                  onChange={(e) => setInviteDisplayName(e.target.value)}
                  maxLength={128}
                  placeholder="예: 홍길동"
                />
              </label>
              <label>
                예정 계정 ID (선택)
                <input
                  value={suggestedId}
                  onChange={(e) => setSuggestedId(e.target.value)}
                  maxLength={64}
                  placeholder="영문·숫자·-_ (비우면 사용자 직접 입력)"
                />
              </label>
              <label>
                부여할 문서 역할
                <select
                  value={inviteRole}
                  onChange={(e) => setInviteRole(e.target.value as DocRole)}
                >
                  <option value="editor">editor (읽기·쓰기)</option>
                  <option value="reader">reader (읽기 전용)</option>
                </select>
              </label>
              <label>
                만료 시간 (시간)
                <input
                  type="number"
                  min={1}
                  max={720}
                  value={inviteHours}
                  onChange={(e) => setInviteHours(e.target.value)}
                />
              </label>
            </div>
            <label className="admin-inline-check">
              <input
                type="checkbox"
                checked={autoFolder}
                onChange={(e) => setAutoFolder(e.target.checked)}
              />
              가입 시 개인 전용 폴더(`users/&lt;id&gt;`) 자동 생성 및 범위 바인딩
            </label>
            {!autoFolder && (
              <label>
                지정 폴더 범위 (scope_root, 비우면 전체 Vault)
                <input
                  value={inviteScopeRoot}
                  onChange={(e) => setInviteScopeRoot(e.target.value)}
                  placeholder="예: team/notes"
                />
              </label>
            )}
            <div>
              <button
                type="submit"
                className="admin-btn-primary"
                disabled={busyKey === 'create-invite'}
              >
                {busyKey === 'create-invite' ? '발급 중…' : '초대 링크 발급'}
              </button>
            </div>
          </form>

          {createdInvite && (
            <div className="admin-created-invite" role="region" aria-label="발급된 초대 링크">
              <strong>발급된 1회용 초대 링크 (지금 한 번만 표시됩니다)</strong>
              <code>{`${window.location.origin}${createdInvite.invite_path}`}</code>
              <div className="admin-row-actions">
                <button type="button" onClick={() => void copyInviteUrl(createdInvite.invite_path)}>
                  링크 복사
                </button>
                <button type="button" onClick={() => setCreatedInvite(null)}>
                  닫기
                </button>
              </div>
            </div>
          )}

          <table className="admin-table">
            <thead>
              <tr>
                <th>상태</th>
                <th>대상/표시명</th>
                <th>역할 · 폴더</th>
                <th>만료 시각</th>
                <th>사용 계정</th>
                <th>작업</th>
              </tr>
            </thead>
            <tbody>
              {invites.map((invite) => (
                <tr key={invite.invite_id}>
                  <td>
                    <span className={`admin-badge admin-badge--${invite.status}`}>
                      {inviteStatusLabel(invite.status)}
                    </span>
                  </td>
                  <td>
                    {invite.suggested_user_id ?? '(자유 입력)'}
                    {invite.display_name ? (
                      <div className="admin-muted">{invite.display_name}</div>
                    ) : null}
                  </td>
                  <td>
                    {invite.doc_role} ·{' '}
                    {invite.auto_create_user_folder
                      ? 'users/<id> 자동 생성'
                      : invite.scope_root || '(전체 Vault)'}
                  </td>
                  <td>{invite.expires_at}</td>
                  <td>{invite.consumed_by ?? '-'}</td>
                  <td>
                    {invite.status === 'active' ? (
                      <button
                        type="button"
                        className="admin-btn-danger"
                        disabled={busyKey !== null}
                        onClick={() => void revokeInvite(invite.invite_id)}
                      >
                        폐기
                      </button>
                    ) : (
                      '-'
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {section === 'audit' && (
        <div className="admin-panel__section">
          <table className="admin-table">
            <thead>
              <tr>
                <th>#</th>
                <th>시각 (UTC)</th>
                <th>이벤트</th>
                <th>수행자</th>
                <th>대상 계정</th>
                <th>세부 내역</th>
              </tr>
            </thead>
            <tbody>
              {auditEvents.map((event) => (
                <tr key={event.seq}>
                  <td>{event.seq}</td>
                  <td>{event.occurred_at}</td>
                  <td>
                    <code>{event.action}</code>
                  </td>
                  <td>{event.actor_user_id ?? '-'}</td>
                  <td>{event.target_user_id ?? '-'}</td>
                  <td>
                    <code className="admin-audit-details">{JSON.stringify(event.details)}</code>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  )
}
