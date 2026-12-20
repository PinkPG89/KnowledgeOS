/**
 * [PWA `/api/sync/v1/*` HTTP 전송 어댑터 및 계약 DTO]
 */

export interface SyncEntityDto {
  entity_id: string
  kind: 'markdown' | 'attachment' | 'folder' | 'knowledge_object'
  path: string
  revision: number
  content_hash?: string
  size_bytes: number
  deleted: boolean
  updated_at: string
}

export interface SyncChangeEventDto {
  seq: number
  entity_id: string
  kind: 'markdown' | 'attachment' | 'folder' | 'knowledge_object'
  path: string
  revision: number
  content_hash?: string
  size_bytes: number
  deleted: boolean
  recorded_at: string
}

export interface RegisterDeviceDto {
  sync_vault_id: string
  log_generation: string
  device_id: string
  device_token: string
  account_id: string
  device_name: string
}

export interface SnapshotPageDto {
  sync_vault_id: string
  log_generation: string
  snapshot_cursor: number
  entities: SyncEntityDto[]
  next_after_entity_id?: string
}

export interface ChangesPageDto {
  sync_vault_id: string
  log_generation: string
  next_cursor: number
  has_more: boolean
  events: SyncChangeEventDto[]
}

export interface SyncOperationReceiptDto {
  operation_id: string
  entity_id: string
  kind: string
  revision: number
  path: string
  content_hash?: string
  deleted: boolean
  change_seq: number
  replayed: boolean
}

export interface SyncConflictErrorDetails {
  reason?: string
  current_revision?: number
  current_hash?: string
  current_path?: string
  deleted?: boolean
}

export type ChangesResult =
  | { kind: 'ok'; page: ChangesPageDto }
  | { kind: 'resnapshot_required'; currentGeneration: string }

export type OperationSubmitResult =
  | { kind: 'ok'; receipt: SyncOperationReceiptDto }
  | { kind: 'conflict'; details: SyncConflictErrorDetails }

export interface SyncApiClient {
  registerDevice(deviceName: string): Promise<RegisterDeviceDto>
  revokeDevice(deviceId: string): Promise<void>
  getSnapshot(deviceToken: string): Promise<SnapshotPageDto>
  getChanges(deviceToken: string, cursor: number, logGeneration: string): Promise<ChangesResult>
  submitOperation(
    deviceToken: string,
    operationId: string,
    operation: Record<string, unknown>,
  ): Promise<OperationSubmitResult>
  getBlobText(deviceToken: string, entityId: string, blobId: string): Promise<string>
}

export class SyncAuthExpiredError extends Error {
  constructor(message = '동기화 기기 인증이 만료되거나 폐기되었습니다.') {
    super(message)
    this.name = 'SyncAuthExpiredError'
  }
}

export class HttpSyncApiClient implements SyncApiClient {
  constructor(private readonly fetchImpl: typeof fetch = fetch) {}

  async registerDevice(deviceName: string): Promise<RegisterDeviceDto> {
    const response = await this.fetchImpl('/api/sync/v1/devices', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ device_name: deviceName }),
    })
    if (!response.ok) {
      throw new Error(`Device registration failed (HTTP ${response.status})`)
    }
    return (await response.json()) as RegisterDeviceDto
  }

  async revokeDevice(deviceId: string): Promise<void> {
    const response = await this.fetchImpl(`/api/sync/v1/devices/${encodeURIComponent(deviceId)}`, {
      method: 'DELETE',
    })
    if (!response.ok && response.status !== 401 && response.status !== 404) {
      throw new Error(`Device revocation failed (HTTP ${response.status})`)
    }
  }

  async getSnapshot(deviceToken: string): Promise<SnapshotPageDto> {
    const response = await this.fetchImpl('/api/sync/v1/snapshot', {
      method: 'GET',
      headers: { Authorization: `Bearer ${deviceToken}` },
      cache: 'no-store',
    })
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (!response.ok) throw new Error(`Snapshot failed (HTTP ${response.status})`)
    return (await response.json()) as SnapshotPageDto
  }

  async getChanges(
    deviceToken: string,
    cursor: number,
    logGeneration: string,
  ): Promise<ChangesResult> {
    const params = new URLSearchParams({
      cursor: String(cursor),
      log_generation: logGeneration,
    })
    const response = await this.fetchImpl(`/api/sync/v1/changes?${params.toString()}`, {
      method: 'GET',
      headers: { Authorization: `Bearer ${deviceToken}` },
      cache: 'no-store',
    })
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (response.status === 409) {
      const body = (await response.json()) as {
        error?: { code?: string; details?: { current_generation?: string } }
      }
      if (body.error?.code === 'resnapshot_required') {
        return {
          kind: 'resnapshot_required',
          currentGeneration: body.error.details?.current_generation ?? '',
        }
      }
    }
    if (!response.ok) throw new Error(`Changes pull failed (HTTP ${response.status})`)
    return { kind: 'ok', page: (await response.json()) as ChangesPageDto }
  }

  async submitOperation(
    deviceToken: string,
    operationId: string,
    operation: Record<string, unknown>,
  ): Promise<OperationSubmitResult> {
    const response = await this.fetchImpl('/api/sync/v1/operations', {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Authorization: `Bearer ${deviceToken}`,
      },
      body: JSON.stringify({ operation_id: operationId, operation }),
    })
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (response.status === 409) {
      const body = (await response.json()) as {
        error?: { details?: SyncConflictErrorDetails }
      }
      return { kind: 'conflict', details: body.error?.details ?? {} }
    }
    if (!response.ok) throw new Error(`Operation submit failed (HTTP ${response.status})`)
    return { kind: 'ok', receipt: (await response.json()) as SyncOperationReceiptDto }
  }

  async getBlobText(deviceToken: string, entityId: string, blobId: string): Promise<string> {
    const params = new URLSearchParams({ entity_id: entityId })
    const response = await this.fetchImpl(
      `/api/sync/v1/blobs/${encodeURIComponent(blobId)}?${params.toString()}`,
      {
        method: 'GET',
        headers: { Authorization: `Bearer ${deviceToken}` },
        cache: 'no-store',
      },
    )
    if (response.status === 401) throw new SyncAuthExpiredError()
    if (!response.ok) throw new Error(`Blob download failed (HTTP ${response.status})`)
    return response.text()
  }
}
