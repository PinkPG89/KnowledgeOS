import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { createMemoryRouter, RouterProvider } from 'react-router'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type {
  AdminClient,
  AuditEventRecord,
  HostedUser,
  InviteRecord,
} from '@/services/adminClient'

import type { WorkspaceAccess } from '../session/webSession'
import WebWorkspace from '../workspace/WebWorkspace'
import Workspace from '../workspace/Workspace'

vi.mock('virtual:pwa-register', () => ({
  registerSW: () => vi.fn().mockResolvedValue(undefined),
}))

function createMockAdminClient(): AdminClient & {
  listUsers: ReturnType<typeof vi.fn>
  updateUser: ReturnType<typeof vi.fn>
  listInvites: ReturnType<typeof vi.fn>
  createInvite: ReturnType<typeof vi.fn>
  revokeInvite: ReturnType<typeof vi.fn>
  listAuditEvents: ReturnType<typeof vi.fn>
} {
  const users: HostedUser[] = [
    {
      id: 'ops',
      display_name: '운영자',
      platform_role: 'ops_admin',
      status: 'active',
      vault_id: 'default',
      doc_role: 'editor',
      scope_root: '',
      storage_quota_bytes: null,
      created_at: '2026-12-24T00:00:00.000Z',
      updated_at: '2026-12-24T00:00:00.000Z',
      disabled_at: null,
    },
    {
      id: 'bob',
      display_name: 'Bob Park',
      platform_role: 'user',
      status: 'pending_approval',
      vault_id: 'default',
      doc_role: 'reader',
      scope_root: '',
      storage_quota_bytes: null,
      created_at: '2026-12-24T01:00:00.000Z',
      updated_at: '2026-12-24T01:00:00.000Z',
      disabled_at: null,
    },
  ]
  const invites: InviteRecord[] = [
    {
      invite_id: 'inv-1',
      suggested_user_id: 'alice',
      display_name: 'Alice',
      doc_role: 'editor',
      scope_root: '',
      auto_create_user_folder: true,
      storage_quota_bytes: null,
      created_by: 'ops',
      expires_at: '2026-12-26T00:00:00.000Z',
      consumed_by: null,
      consumed_at: null,
      revoked_at: null,
      created_at: '2026-12-24T00:00:00.000Z',
      status: 'active',
    },
  ]
  const events: AuditEventRecord[] = [
    {
      seq: 2,
      actor_user_id: 'ops',
      target_user_id: 'alice',
      action: 'invite_created',
      details: { invite_id: 'inv-1' },
      occurred_at: '2026-12-24T00:10:00.000Z',
    },
    {
      seq: 1,
      actor_user_id: 'ops',
      target_user_id: 'ops',
      action: 'bootstrap_admin',
      details: { platform_role: 'ops_admin' },
      occurred_at: '2026-12-24T00:00:00.000Z',
    },
  ]

  return {
    listUsers: vi.fn().mockResolvedValue(users),
    updateUser: vi.fn().mockResolvedValue({
      user: { ...users[1], status: 'active', doc_role: 'editor', scope_root: 'team/notes' },
      revoked_sessions: 1,
      revoked_api_tokens: 1,
      revoked_sync_devices: 1,
    }),
    listInvites: vi.fn().mockResolvedValue(invites),
    createInvite: vi.fn().mockResolvedValue({
      invite: invites[0],
      invite_token: 'a'.repeat(64),
      invite_path: `/?invite=${'a'.repeat(64)}`,
    }),
    revokeInvite: vi.fn().mockResolvedValue(undefined),
    listAuditEvents: vi.fn().mockResolvedValue(events),
  }
}

function createWorkspaceAccess(adminClient?: AdminClient): WorkspaceAccess {
  return {
    canEdit: true,
    root: '',
    draftNamespace: 'ops',
    isOpsAdmin: Boolean(adminClient),
    adminClient,
    markdownClient: {
      readFile: vi.fn(),
      updateFile: vi.fn(),
      createFile: vi.fn(),
    },
    treeClient: {
      listDirectory: vi.fn().mockResolvedValue({ path: '', entries: [] }),
    },
    searchClient: {
      search: vi.fn().mockResolvedValue({ query: '', limit: 20, results: [] }),
    },
  }
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
  setter?.call(input, value)
  input.dispatchEvent(new Event('input', { bubbles: true }))
  input.dispatchEvent(new Event('change', { bubbles: true }))
}

describe('Hosted registration and OpsAdmin panel', () => {
  let container: HTMLDivElement
  let root: Root

  afterEach(async () => {
    if (root) await act(async () => root.unmount())
    container?.remove()
    window.history.replaceState({}, '', '/')
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
  })

  it('hides admin button for regular users and opens full admin workflows for ops_admin', async () => {
    const regularAccess = createWorkspaceAccess(undefined)
    const routerRegular = createMemoryRouter(
      [
        {
          path: '*',
          element: (
            <Workspace
              account="alice"
              access={regularAccess}
              onLogout={vi.fn()}
              logoutPending={false}
              logoutError=""
            />
          ),
        },
      ],
      { initialEntries: ['/'] },
    )

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () => {
      root.render(<RouterProvider router={routerRegular} />)
    })
    expect(container.querySelector('.workspace-admin-toggle')).toBeNull()

    const adminClient = createMockAdminClient()
    const adminAccess = createWorkspaceAccess(adminClient)
    const routerAdmin = createMemoryRouter(
      [
        {
          path: '*',
          element: (
            <Workspace
              account="ops"
              access={adminAccess}
              onLogout={vi.fn()}
              logoutPending={false}
              logoutError=""
            />
          ),
        },
      ],
      { initialEntries: ['/'] },
    )

    await act(async () => {
      root.render(<RouterProvider router={routerAdmin} />)
    })

    const adminButton = container.querySelector('.workspace-admin-toggle') as HTMLButtonElement
    expect(adminButton).not.toBeNull()

    await act(async () => {
      adminButton.click()
    })

    expect(adminClient.listUsers).toHaveBeenCalled()
    expect(container.textContent).toContain('계정 및 권한 관리')
    expect(container.textContent).toContain('bob')
    expect(container.textContent).toContain('승인 대기')

    // Approve pending user bob
    const approveBtn = Array.from(container.querySelectorAll('button')).find(
      (b) => b.textContent === '승인',
    ) as HTMLButtonElement
    await act(async () => {
      approveBtn.click()
    })
    expect(adminClient.updateUser).toHaveBeenCalledWith(
      'bob',
      expect.objectContaining({ status: 'active' }),
    )

    // Switch to invites tab and issue a 1-time invite
    const invitesTab = Array.from(container.querySelectorAll('[role="tab"]')).find((b) =>
      b.textContent?.includes('초대 링크'),
    ) as HTMLButtonElement
    await act(async () => {
      invitesTab.click()
    })
    const form = container.querySelector('.admin-invite-form') as HTMLFormElement
    await act(async () => {
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    })
    expect(adminClient.createInvite).toHaveBeenCalledWith(
      expect.objectContaining({ doc_role: 'editor', auto_create_user_folder: true }),
    )
    expect(container.textContent).toContain(`/?invite=${'a'.repeat(64)}`)

    // Switch to audit tab
    const auditTab = Array.from(container.querySelectorAll('[role="tab"]')).find((b) =>
      b.textContent?.includes('감사 이력'),
    ) as HTMLButtonElement
    await act(async () => {
      auditTab.click()
    })
    expect(container.textContent).toContain('bootstrap_admin')
    expect(container.textContent).toContain('invite_created')
  })

  it('auto-loads invite preview from URL query and completes invite registration', async () => {
    const token = 'b'.repeat(64)
    window.history.replaceState({}, '', `/?invite=${token}`)

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input)
      if (url === '/api/web/auth-config') {
        return new Response(
          JSON.stringify({ hosted_accounts: true, allow_self_registration: false }),
          { status: 200 },
        )
      }
      if (url === '/api/web/session') {
        return new Response(null, { status: 401 })
      }
      if (url === `/api/web/invites/${token}`) {
        return new Response(
          JSON.stringify({
            invite_id: 'inv-42',
            suggested_user_id: 'alice',
            display_name: 'Alice Kim',
            doc_role: 'editor',
            scope_root: '',
            auto_create_user_folder: true,
            expires_at: '2026-12-26T00:00:00.000Z',
          }),
          { status: 200 },
        )
      }
      if (url === '/api/web/register') {
        return new Response(
          JSON.stringify({
            id: 'alice',
            display_name: 'Alice Kim',
            status: 'active',
            role: 'editor',
            root: 'users/alice',
          }),
          { status: 201 },
        )
      }
      return new Response(null, { status: 404 })
    })
    vi.stubGlobal('fetch', fetchMock)

    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)

    await act(async () => {
      root.render(<WebWorkspace />)
    })

    // 1회용 초대 토큰은 파싱 직후 브라우저 주소창/히스토리에서 즉시 제거되어야 한다.
    expect(window.location.search).toBe('')
    expect(container.textContent).toContain('초대 확인됨')
    expect(container.textContent).toContain('users/<id>')

    const passwordInput = container.querySelector('input[name="password"]') as HTMLInputElement
    const confirmInput = container.querySelector(
      'input[name="password_confirm"]',
    ) as HTMLInputElement
    await act(async () => {
      setInputValue(passwordInput, 'alice-super-secret-password-2026!')
      setInputValue(confirmInput, 'alice-super-secret-password-2026!')
    })

    const form = container.querySelector('form[aria-label="회원가입"]') as HTMLFormElement
    await act(async () => {
      form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))
    })

    expect(fetchMock).toHaveBeenCalledWith(
      '/api/web/register',
      expect.objectContaining({ method: 'POST' }),
    )
    expect(container.textContent).toContain("계정 'alice'이(가) 생성되었습니다.")
    expect(container.textContent).toContain('users/alice')
  })
})
