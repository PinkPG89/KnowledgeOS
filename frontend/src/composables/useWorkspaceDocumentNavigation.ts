/**
 * [Workspace Document Navigation Composable]
 * 
 * 워크스페이스 내에서 문서를 열거나 새로 생성된 문서를 열 때
 * 라우터 이동 및 모바일 패널 자동 닫기, 트리 갱신을 조합해 처리하는 커스텀 훅입니다.
 */

import { useRouter } from 'vue-router'

import { useLayoutStore } from '@/stores/layout'
import { useTreeStore } from '@/stores/tree'
import { directParentPath } from '@/utils/canonicalPath'

export function useWorkspaceDocumentNavigation() {
  const router = useRouter()
  const layout = useLayoutStore()
  const tree = useTreeStore()

  /** 지정된 경로의 마크다운 문서 페이지로 이동 */
  async function openDocument(path: string) {
    await router.push({ name: 'file', params: { path } })
    if (layout.viewportMode === 'mobile') layout.closeMobilePanel()
  }

  /** 새로 생성된 문서의 부모 디렉토리 트리를 새로고침한 뒤 해당 문서로 이동 */
  async function openCreatedDocument(path: string) {
    await tree.refreshDirectory(directParentPath(path))
    await openDocument(path)
  }

  return { openCreatedDocument, openDocument }
}

