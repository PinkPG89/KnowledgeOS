import AiDraftPanel from '../ai/AiDraftPanel'
import ObjectsPanel from '../objects/ObjectsPanel'
import OfflineSyncPanel from '../offline/OfflineSyncPanel'
import type { WorkspaceAccess } from '../session/webSession'
import FileTreePanel from './FileTreePanel'
import SearchPanel from './SearchPanel'
import { useNavigationSearch } from './useNavigationSearch'
import { useNavigationTree } from './useNavigationTree'
import './navigation.css'

export type NavigationMode = 'files' | 'search' | 'objects' | 'ai' | 'offline'

export interface NavigationProps {
  access: WorkspaceAccess
  activePath: string | null
  online?: boolean
  onOpen: (path: string) => void
  mode: NavigationMode
  onModeChange: (mode: NavigationMode) => void
}

export default function Navigation({
  access,
  activePath,
  online = true,
  onOpen,
  mode,
  onModeChange,
}: NavigationProps) {
  const treeProps = useNavigationTree(access, activePath, onOpen)
  const searchProps = useNavigationSearch(access.searchClient, onOpen)

  return (
    <aside className="navigation" aria-label="문서 탐색">
      <div className="navigation__switch" role="tablist" aria-label="탐색 모드">
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'files'}
          onClick={() => onModeChange('files')}
        >
          파일
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'search'}
          onClick={() => onModeChange('search')}
        >
          검색
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'objects'}
          onClick={() => onModeChange('objects')}
        >
          객체
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'ai'}
          onClick={() => onModeChange('ai')}
        >
          AI 초안
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={mode === 'offline'}
          onClick={() => onModeChange('offline')}
        >
          오프라인
        </button>
      </div>
      {mode === 'files' && <FileTreePanel {...treeProps} />}
      {mode === 'search' && <SearchPanel {...searchProps} />}
      {mode === 'objects' && <ObjectsPanel client={access.objectClient} />}
      {mode === 'ai' && (
        <AiDraftPanel
          client={access.aiDraftClient}
          canEdit={access.canEdit}
          root={access.root}
          onOpen={onOpen}
        />
      )}
      {mode === 'offline' && (
        <OfflineSyncPanel
          store={access.offlineStore}
          client={access.syncClient}
          canEdit={access.canEdit}
          online={online}
          activePath={activePath}
          onOpen={onOpen}
        />
      )}
    </aside>
  )
}
