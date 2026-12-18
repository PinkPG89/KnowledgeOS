# KnowledgeOS Frontend

React, TypeScript와 React Router로 구성한 Markdown 작업공간입니다. Vite의 기본 진입점에서 파일 탐색, 검색, CodeMirror 편집과 저장을 제공하며 기존 Axum API와 IndexedDB 초안 저장소를 사용합니다.

오프라인 앱 shell과 IndexedDB 초안이 현재 구현되어 있다. 사용자가 선택한 원본 자료의 오프라인 검색·편집, 기기 동기화는 [PWA 확장 설계](../docs/frontend-components.md#오프라인-pwa-확장-설계)와 [로드맵](../docs/roadmap.md)의 후속 범위를 따른다.

## Requirements

- Node.js `^20.19.0 || >=22.12.0`
- npm lockfile 기반 설치

## Commands

```sh
npm ci
npm run dev
npm run validate
```

- `npm run dev`: Vite development server
- `npm run test:unit`: React 동작, 공통 API 계약과 기존 Vue의 비교 테스트
- `npm run build`: type check와 production PWA build
- `npm run verify:pwa`: manifest, service worker와 install icon 확인
- `npm run validate`: lint, format check, type check, test와 build 전체 검증

기존 Vue 소스는 비교 테스트에 사용합니다. 제품 빌드는 `src/react/main.tsx`에서 시작합니다.
