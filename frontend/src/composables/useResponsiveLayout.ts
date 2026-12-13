/**
 * [Responsive Layout Composable]
 * 
 * 미디어 쿼리(`DESKTOP_LAYOUT_QUERY`) 및 `matchMedia` 이벤트 리스너를 통해
 * 화면 크기 변경에 따른 데스크톱/모바일 뷰포트 모드를 자동 갱신하는 반응형 훅입니다.
 */

import { onBeforeUnmount, onMounted } from 'vue'

import { DESKTOP_LAYOUT_QUERY, useLayoutStore } from '@/stores/layout'
import { getBrowserStorage } from '@/utils/browserStorage'

export function useResponsiveLayout() {
  const layout = useLayoutStore()
  let mediaQuery: MediaQueryList | undefined

  /** 뷰포트 모드 적용 헬퍼 */
  const applyViewport = (matches: boolean) => {
    layout.setViewportMode(matches ? 'desktop' : 'mobile')
  }

  /** 미디어 쿼리 상태 변경 이벤트 핸들러 */
  const handleChange = (event: MediaQueryListEvent) => {
    applyViewport(event.matches)
  }

  onMounted(() => {
    layout.restoreDesktopPreference(getBrowserStorage())
    mediaQuery = globalThis.matchMedia(DESKTOP_LAYOUT_QUERY)
    applyViewport(mediaQuery.matches)
    mediaQuery.addEventListener('change', handleChange)
  })

  onBeforeUnmount(() => {
    mediaQuery?.removeEventListener('change', handleChange)
  })

  return layout
}

