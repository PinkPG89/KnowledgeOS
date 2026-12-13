<!--
  [Main Workspace View Component]
  KnowledgeOS 메인 워크스페이스 뷰입니다.
  라우트 경로 변경에 따른 문서 열기, 라우트 이탈 시 unsaved changes 이탈 확인 컨펌창을 관장합니다.
-->
<script setup lang="ts">
import { computed, watch } from 'vue'
import { onBeforeRouteLeave, onBeforeRouteUpdate, useRoute } from 'vue-router'

import WorkspaceShell from '@/components/workspace/WorkspaceShell.vue'
import { useWorkspaceDocumentNavigation } from '@/composables/useWorkspaceDocumentNavigation'
import { useDocumentStore } from '@/stores/document'
import { useTreeStore } from '@/stores/tree'

const route = useRoute()
const documentState = useDocumentStore()
const tree = useTreeStore()
const { openCreatedDocument, openDocument } = useWorkspaceDocumentNavigation()

/** 현재 라우트의 마크다운 파일 경로 파라미터 */
const routePath = computed(() => {
  const path = route.params.path
  if (typeof path === 'string' && path) return path
  if (Array.isArray(path) && path.length > 0) return path.join('/')
  return null
})

/** 미저장 변경사항이 존재하는 경우 라우트 이동 전 이탈 확인 메시지 노출 */
function confirmDocumentChange() {
  if (!documentState.hasUnsavedChanges) return true
  return window.confirm('저장하지 않은 변경은 브라우저 초안으로 보관됩니다. 이동하시겠습니까?')
}

onBeforeRouteUpdate((to, from) => {
  if (to.params.path === from.params.path) return true
  return confirmDocumentChange()
})

onBeforeRouteLeave(() => confirmDocumentChange())

/** 라우트 경로 변경 시 파일 열기 및 파일 트리 동기화 */
watch(
  routePath,
  (path) => {
    if (!path) {
      documentState.clearFile()
      tree.selectNode(null)
      return
    }

    tree.selectNode(null)
    void documentState.openFile(path)
    void tree.revealPath(path)
  },
  { immediate: true },
)
</script>

<template>
  <WorkspaceShell @document-created="openCreatedDocument" @open-file="openDocument" />
</template>

