import type { WorkspaceAccess } from '../session/webSession'
import FileTreePanel from './FileTreePanel'
import SearchPanel from './SearchPanel'
import { useNavigationSearch } from './useNavigationSearch'
import { useNavigationTree } from './useNavigationTree'
import './navigation.css'

export type NavigationMode = 'files' | 'search'

export interface NavigationProps {
  access: WorkspaceAccess
  activePath: string | null
  onOpen: (path: string) => void
  mode: NavigationMode
  onModeChange: (mode: NavigationMode) => void
}

export default function Navigation({
  access,
  activePath,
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
      </div>
      {mode === 'files' ? <FileTreePanel {...treeProps} /> : <SearchPanel {...searchProps} />}
    </aside>
  )
}
