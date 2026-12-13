/**
 * [PWA State Pinia Store]
 * 
 * Service Worker 등록, 오프라인 준비 완료(Offline Ready),
 * 신규 앱 업데이트 가용 상태 등을 관리하는 PWA 스토어입니다.
 */

import { ref } from 'vue'
import { defineStore } from 'pinia'

export const usePwaStore = defineStore('pwa', () => {
  /** 오프라인 캐싱 준비 완료 여부 */
  const offlineReady = ref(false)
  /** 신규 버전 업데이트 가능 여부 */
  const updateAvailable = ref(false)
  /** Service Worker 등록 실패 여부 */
  const registrationFailed = ref(false)

  function markOfflineReady() {
    offlineReady.value = true
  }

  function markUpdateAvailable() {
    updateAvailable.value = true
  }

  function markRegistrationFailed() {
    registrationFailed.value = true
  }

  function dismissOfflineReady() {
    offlineReady.value = false
  }

  return {
    offlineReady,
    updateAvailable,
    registrationFailed,
    markOfflineReady,
    markUpdateAvailable,
    markRegistrationFailed,
    dismissOfflineReady,
  }
})

