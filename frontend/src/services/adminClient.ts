export type AccountStatus = 'pending_approval' | 'active' | 'disabled'
export type DocRole = 'reader' | 'editor'
export type PlatformRole = 'user' | 'ops_admin'

export interface AuthConfig {
  hosted_accounts: boolean
  allow_self_registration: boolean
}

export interface InvitePreview {
  invite_id: string
  suggested_user_id: string | null
  display_name: string
  doc_role: DocRole
  scope_root: string
  auto_create_user_folder: boolean
  expires_at: string
}

export interface RegisterAccountInput {
  id: string
  password: string
  display_name?: string
  invite_token?: string
}

export interface RegisterAccountResult {
  id: string
  display_name: string
  status: AccountStatus
  role: DocRole
  root: string
}

export interface HostedUser {
  id: string
  display_name: string
  platform_role: PlatformRole
  status: AccountStatus
  vault_id: string
  doc_role: DocRole
  scope_root: string
  storage_quota_bytes: number | null
  created_at: string
  updated_at: string
  disabled_at: string | null
}

export interface InviteRecord {
  invite_id: string
  suggested_user_id: string | null
  display_name: string
  doc_role: DocRole
  scope_root: string
  auto_create_user_folder: boolean
  storage_quota_bytes: number | null
  created_by: string
  expires_at: string
  consumed_by: string | null
  consumed_at: string | null
  revoked_at: string | null
  created_at: string
  status: 'active' | 'consumed' | 'revoked' | 'expired' | string
}

export interface CreateInviteInput {
  suggested_user_id?: string
  display_name?: string
  doc_role: DocRole
  scope_root?: string
  auto_create_user_folder?: boolean
  expires_in_hours?: number
}

export interface CreateInviteResult {
  invite: InviteRecord
  invite_token: string
  invite_path: string
}

export interface UpdateUserInput {
  display_name?: string
  status?: AccountStatus
  doc_role?: DocRole
  scope_root?: string
  auto_create_user_folder?: boolean
  platform_role?: PlatformRole
}

export interface UpdateUserResult {
  user: HostedUser
  revoked_sessions: number
  revoked_api_tokens: number
  revoked_sync_devices: number
}

export interface ApiTokenRecord {
  token_id: string
  user_id: string
  label: string
  doc_role: DocRole
  scope_root: string
  expires_at: string | null
  last_used_at: string | null
  revoked_at: string | null
  created_at: string
}

export interface CreateApiTokenInput {
  label: string
  doc_role?: DocRole
  scope_root?: string
  expires_in_days?: number
}

export interface CreateApiTokenResult {
  token: ApiTokenRecord
  raw_token: string
}

export interface AuditEventRecord {
  seq: number
  actor_user_id: string | null
  target_user_id: string | null
  action: string
  details: Record<string, unknown>
  occurred_at: string
}

export interface AdminClient {
  listUsers(): Promise<HostedUser[]>
  updateUser(id: string, patch: UpdateUserInput): Promise<UpdateUserResult>
  listInvites(): Promise<InviteRecord[]>
  createInvite(input: CreateInviteInput): Promise<CreateInviteResult>
  revokeInvite(inviteId: string): Promise<void>
  listAuditEvents(limit?: number): Promise<AuditEventRecord[]>
}

export interface ApiTokenClient {
  listMyTokens(): Promise<ApiTokenRecord[]>
  createMyToken(input: CreateApiTokenInput): Promise<CreateApiTokenResult>
  revokeMyToken(tokenId: string): Promise<void>
}

export class AdminApiError extends Error {
  readonly status: number
  readonly code: string

  constructor(status: number, code: string, message: string) {
    super(message)
    this.status = status
    this.code = code
  }
}

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>

async function parseError(response: Response): Promise<AdminApiError> {
  try {
    const body = (await response.json()) as { error?: { code?: string; message?: string } }
    return new AdminApiError(
      response.status,
      body.error?.code ?? 'request_failed',
      body.error?.message ?? `HTTP ${response.status}`,
    )
  } catch {
    return new AdminApiError(response.status, 'request_failed', `HTTP ${response.status}`)
  }
}

export async function fetchAuthConfig(fetchImpl: FetchLike = fetch): Promise<AuthConfig> {
  try {
    const response = await fetchImpl('/api/web/auth-config', { cache: 'no-store' })
    if (!response.ok) {
      return { hosted_accounts: false, allow_self_registration: false }
    }
    return (await response.json()) as AuthConfig
  } catch {
    return { hosted_accounts: false, allow_self_registration: false }
  }
}

export async function fetchInvitePreview(
  token: string,
  fetchImpl: FetchLike = fetch,
): Promise<InvitePreview> {
  const response = await fetchImpl(`/api/web/invites/${encodeURIComponent(token)}`, {
    cache: 'no-store',
  })
  if (!response.ok) throw await parseError(response)
  return (await response.json()) as InvitePreview
}

export async function submitRegistration(
  input: RegisterAccountInput,
  fetchImpl: FetchLike = fetch,
): Promise<RegisterAccountResult> {
  const response = await fetchImpl('/api/web/register', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    cache: 'no-store',
    body: JSON.stringify(input),
  })
  if (!response.ok) throw await parseError(response)
  return (await response.json()) as RegisterAccountResult
}

export class HttpAdminClient implements AdminClient {
  private readonly fetchImpl: FetchLike

  constructor(fetchImpl: FetchLike = fetch) {
    this.fetchImpl = fetchImpl
  }

  async listUsers(): Promise<HostedUser[]> {
    const response = await this.fetchImpl('/api/admin/users')
    if (!response.ok) throw await parseError(response)
    const body = (await response.json()) as { users: HostedUser[] }
    return body.users
  }

  async updateUser(id: string, patch: UpdateUserInput): Promise<UpdateUserResult> {
    const response = await this.fetchImpl(`/api/admin/users/${encodeURIComponent(id)}`, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(patch),
    })
    if (!response.ok) throw await parseError(response)
    return (await response.json()) as UpdateUserResult
  }

  async listInvites(): Promise<InviteRecord[]> {
    const response = await this.fetchImpl('/api/admin/invites')
    if (!response.ok) throw await parseError(response)
    const body = (await response.json()) as { invites: InviteRecord[] }
    return body.invites
  }

  async createInvite(input: CreateInviteInput): Promise<CreateInviteResult> {
    const response = await this.fetchImpl('/api/admin/invites', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(input),
    })
    if (!response.ok) throw await parseError(response)
    return (await response.json()) as CreateInviteResult
  }

  async revokeInvite(inviteId: string): Promise<void> {
    const response = await this.fetchImpl(`/api/admin/invites/${encodeURIComponent(inviteId)}`, {
      method: 'DELETE',
    })
    if (!response.ok) throw await parseError(response)
  }

  async listAuditEvents(limit = 50): Promise<AuditEventRecord[]> {
    const response = await this.fetchImpl(`/api/admin/audit?limit=${limit}`)
    if (!response.ok) throw await parseError(response)
    const body = (await response.json()) as { events: AuditEventRecord[] }
    return body.events
  }
}

export class HttpApiTokenClient implements ApiTokenClient {
  private readonly fetchImpl: FetchLike

  constructor(fetchImpl: FetchLike = fetch) {
    this.fetchImpl = fetchImpl
  }

  async listMyTokens(): Promise<ApiTokenRecord[]> {
    const response = await this.fetchImpl('/api/web/tokens')
    if (!response.ok) throw await parseError(response)
    const body = (await response.json()) as { tokens: ApiTokenRecord[] }
    return body.tokens
  }

  async createMyToken(input: CreateApiTokenInput): Promise<CreateApiTokenResult> {
    const response = await this.fetchImpl('/api/web/tokens', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(input),
    })
    if (!response.ok) throw await parseError(response)
    return (await response.json()) as CreateApiTokenResult
  }

  async revokeMyToken(tokenId: string): Promise<void> {
    const response = await this.fetchImpl(`/api/web/tokens/${encodeURIComponent(tokenId)}`, {
      method: 'DELETE',
    })
    if (!response.ok) throw await parseError(response)
  }
}
