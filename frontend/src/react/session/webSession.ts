import type { AdminClient, ApiTokenClient, PlatformRole } from '@/services/adminClient'
import type { AiDraftClient } from '@/services/aiDraftClient'
import type { MarkdownClient, MarkdownCreateClient } from '@/services/markdownClient'
import type { ObjectClient } from '@/services/objectClient'
import type { OfflineSyncStore } from '@/services/offlineSyncStore'
import type { SearchClient } from '@/services/searchClient'
import type { SyncApiClient } from '@/services/syncClient'
import type { TreeClient } from '@/services/treeClient'
import type { VaultOpsClient } from '@/services/vaultOpsClient'

export interface WebSession {
  id: string
  role: 'reader' | 'editor'
  root: string
  platform_role?: PlatformRole
}

export interface WorkspaceAccess {
  canEdit: boolean
  root: string
  draftNamespace: string
  isOpsAdmin?: boolean
  markdownClient: MarkdownClient & MarkdownCreateClient
  treeClient: TreeClient
  searchClient: SearchClient
  vaultOpsClient?: VaultOpsClient
  objectClient?: ObjectClient
  aiDraftClient?: AiDraftClient
  syncClient?: SyncApiClient
  offlineStore?: OfflineSyncStore
  adminClient?: AdminClient
  tokenClient?: ApiTokenClient
}
