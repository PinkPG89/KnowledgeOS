import type { MarkdownClient, MarkdownCreateClient } from '@/services/markdownClient'
import type { SearchClient } from '@/services/searchClient'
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
}
