import type { AiDraftClient } from '@/services/aiDraftClient'
import type { MarkdownClient, MarkdownCreateClient } from '@/services/markdownClient'
import type { ObjectClient } from '@/services/objectClient'
import type { OfflineSyncStore } from '@/services/offlineSyncStore'
import type { SearchClient } from '@/services/searchClient'
import type { SyncApiClient } from '@/services/syncClient'
import type { TreeClient } from '@/services/treeClient'

export interface WebSession {
  id: string
  role: 'reader' | 'editor'
  root: string
}

export interface WorkspaceAccess {
  canEdit: boolean
  root: string
  draftNamespace: string
  markdownClient: MarkdownClient & MarkdownCreateClient
  treeClient: TreeClient
  searchClient: SearchClient
  objectClient?: ObjectClient
  aiDraftClient?: AiDraftClient
  syncClient?: SyncApiClient
  offlineStore?: OfflineSyncStore
}
