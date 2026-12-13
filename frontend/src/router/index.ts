/**
 * [Vue Router Navigation Configuration]
 * 
 * KnowledgeOS 뷰포트 라우팅 매핑 정의 모듈입니다.
 * - `/` : 루트 워크스페이스 뷰
 * - `/files/:path(*)` : 특정 마크다운 문서 오픈 뷰
 * - `/:pathMatch(.*)*` : 404 Not Found 뷰
 */

import { createRouter, createWebHistory, type RouterHistory, type RouteRecordRaw } from 'vue-router'

export const routes: RouteRecordRaw[] = [
  {
    path: '/',
    name: 'workspace',
    component: () => import('@/views/WorkspaceView.vue'),
  },
  {
    path: '/files/:path(.*)',
    name: 'file',
    component: () => import('@/views/WorkspaceView.vue'),
  },
  {
    path: '/:pathMatch(.*)*',
    name: 'not-found',
    component: () => import('@/views/NotFoundView.vue'),
  },
]

/** 라우터 인스턴스 팩토리 함수 */
export function createAppRouter(
  history: RouterHistory = createWebHistory(import.meta.env.BASE_URL),
) {
  return createRouter({ history, routes })
}

export default createAppRouter()

