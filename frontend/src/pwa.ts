/**
 * [PWA Service Worker Registration Module]
 * 
 * Vite PWA 가상 모듈(`virtual:pwa-register`)을 동적으로 임포트하여
 * Service Worker 등록 및 오프라인/업데이트 핸들러를 바인딩합니다.
 */

import type { Pinia } from 'pinia'
import type { Router } from 'vue-router'

import { usePwaStore } from '@/stores/pwa'

let applyUpdate: ((reloadPage?: boolean) => Promise<void>) | undefined

/** Service Worker 등록 및 이벤트 바인딩 */
export async function registerPwa(router: Router, pinia: Pinia) {
  await router.isReady()

  const pwa = usePwaStore(pinia)

  try {
    const { registerSW } = await import('virtual:pwa-register')
    applyUpdate = registerSW({
      immediate: true,
      onOfflineReady: () => pwa.markOfflineReady(),
      onNeedRefresh: () => pwa.markUpdateAvailable(),
      onRegisterError: () => pwa.markRegistrationFailed(),
    })
  } catch {
    pwa.markRegistrationFailed()
  }
}

/** PWA 신규 버전 업데이트 및 페이지 새로고침 트리거 */
export async function updatePwa() {
  await applyUpdate?.(true)
}

