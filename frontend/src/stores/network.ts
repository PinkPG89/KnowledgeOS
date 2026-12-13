/**
 * [Network Status Pinia Store]
 * 
 * 브라우저의 online/offline 이벤트를 감지하여 현재 온라인 연결 상태를
 * 실시간 반응형(reactive) 상태로 제공하는 Pinia 스토어입니다.
 */

import { computed, ref } from 'vue'
import { defineStore } from 'pinia'

export const useNetworkStore = defineStore('network', () => {
  /** 온라인 연결 여부 */
  const isOnline = ref(typeof navigator === 'undefined' ? true : navigator.onLine)
  let listening = false

  /** 연결 상태 라벨 ("온라인" | "오프라인") */
  const label = computed(() => (isOnline.value ? '온라인' : '오프라인'))

  /** 브라우저 navigator.onLine 상태동기화 */
  function syncFromBrowser() {
    isOnline.value = navigator.onLine
  }

  /** window online/offline 이벤트 리스너 등록 */
  function startListening() {
    if (typeof window === 'undefined' || listening) {
      return
    }

    listening = true
    syncFromBrowser()
    window.addEventListener('online', syncFromBrowser)
    window.addEventListener('offline', syncFromBrowser)
  }

  /** window online/offline 이벤트 리스너 제거 */
  function stopListening() {
    if (typeof window === 'undefined' || !listening) {
      return
    }

    listening = false
    window.removeEventListener('online', syncFromBrowser)
    window.removeEventListener('offline', syncFromBrowser)
  }

  return { isOnline, label, startListening, stopListening }
})

