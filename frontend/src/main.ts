/**
 * [Frontend Application Main Entrypoint]
 * 
 * Vue 3 애플리케이션 초기화, Pinia 상태 관리자, 라우터 등록,
 * 네트워크 이벤터 및 PWA Service Worker를 구동하는 진입점입니다.
 */

import { createApp } from 'vue'
import { createPinia } from 'pinia'

import App from './App.vue'
import router from './router'
import { registerPwa } from './pwa'
import { useNetworkStore } from './stores/network'
import './assets/main.css'

// 1. Vue 애플리케이션 및 Pinia 스토어 생성
const app = createApp(App)
const pinia = createPinia()

app.use(pinia)
app.use(router)

// 2. 네트워크 상태 리스너 구동 및 DOM 마운트
useNetworkStore(pinia).startListening()
app.mount('#app')

// 3. PWA Service Worker 비동기 등록
void registerPwa(router, pinia)

