<!-- 
  [Root App Component]
  KnowledgeOS 최상위 루트 셸 컴포넌트입니다.
  RouterView를 통한 뷰 전환 및 PWA 업데이트 알림 패널을 포함합니다.
-->
<script setup lang="ts">
import PwaStatusPanel from '@/components/PwaStatusPanel.vue'
</script>

<template>
  <div class="app-shell">
    <RouterView />
    <PwaStatusPanel />
  </div>
</template>

<style scoped>
.app-shell {
  min-height: 100dvh;
}
</style>

