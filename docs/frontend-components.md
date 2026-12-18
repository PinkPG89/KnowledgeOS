# Frontend Components

- 상태: Accepted
- 최종 갱신: 2026-12-18

제품 진입점은 [`frontend/src/react/main.tsx`](../frontend/src/react/main.tsx)입니다. React 화면은 `/files/…` 딥링크, Axum 파일·트리·검색 API와 계정별 IndexedDB 초안을 사용합니다. Vue 소스와 테스트는 전환 결과를 비교하는 데 사용합니다. [호환성 검증](hosting-redesign.md#브라우저-ui-전환)

| 디렉터리 | 현재 화면과 역할 |
| --- | --- |
| [`workspace/`](../frontend/src/react/workspace/) | `WebWorkspace`에서 로그인 상태에 맞는 화면을 열고, `Workspace`에서 데스크톱·모바일 배치와 문서 이동, 미저장 이탈을 처리합니다. `PwaNotice`는 오프라인과 업데이트를 안내합니다. |
| [`session/`](../frontend/src/react/session/) | `useWebSession`이 세션 확인과 로그인·로그아웃, 탭 간 상태 갱신, 계정에 묶인 API 요청을 관리합니다. |
| [`navigation/`](../frontend/src/react/navigation/) | `Navigation`이 파일과 검색 탭을 연결합니다. `useNavigationTree`와 `useNavigationSearch`가 요청과 상태를 관리하고, `FileTreePanel`과 `SearchPanel`이 각각의 화면을 표시합니다. 탭을 바꿔도 펼친 폴더와 검색 상태가 보존됩니다. |
| [`document/`](../frontend/src/react/document/) | `DocumentPane`은 편집·미리보기 UI를 연결합니다. `useCodeMirrorEditor`는 편집기 인스턴스와 입력 조합을, `useDocumentWorkflow`는 문서 조회, hash 기반 저장, 충돌과 계정별 브라우저 초안 복구를 관리합니다. |

## 오프라인 PWA 확장 (설계)

현재 PWA의 service worker는 앱 shell과 빌드 asset을 보관하고 IndexedDB는 계정별 초안 복구에 사용한다. 세션·문서·검색 API는 서버 연결에 의존한다.

사용자가 선택한 자료의 원본, identity/base, outbox, cursor 및 account/Vault namespace를 IndexedDB에 추가하는 단계에서 오프라인 열람·편집·검색을 구현한다. 앱 shell 업데이트와 자료 저장 schema migration, 저장 공간 부족 및 eviction, 로그아웃·계정 변경 시 로컬 자료의 안전한 격리를 검증한다. 공통 service worker cache에는 보호된 계정 API 응답을 담지 않는다.

편집 UI는 로컬 저장 완료와 동기화 완료를 구분하고, 충돌에서 원문을 확인할 수 있게 한다. 자세한 데이터와 권한 계약은 [데이터 모델](data-model.md), 단계별 기준은 [로드맵](roadmap.md#4-galaxy-및-웹-오프라인-확장)을 따른다.

아래 화면·컴포넌트의 상세 기록에는 초기 Vue 설계 및 후속 후보가 포함되어 있다. 제품 진입점과 현재 실행 상태는 이 문서 상단 및 [개발 안내](development.md)를 따른다.

## 결론

KnowledgeOS의 frontend는 모바일 우선 파일 작업공간입니다. 첫 화면은 랜딩 페이지가 아니라 파일 트리, 검색, Markdown editor에 바로 접근하는 작업 화면이어야 합니다.

## 선택 이유

목표 사용자는 짧은 모바일 캡처와 긴 PC 편집을 모두 수행합니다. 따라서 UI는 노트앱처럼 가볍게 열리고, 코드 에디터처럼 경로와 변경 상태를 명확히 보여줘야 합니다.

## 후속 화면 설계

`InspectorPanel`, CommandPalette 등 후속 기능을 포함한 화면 구상입니다.

```text
AppShell
├── TopBar
├── NavigationRail / BottomNav
├── FileTreePanel
├── EditorPane
├── SearchPanel
└── InspectorPanel
```

모바일에서는 패널을 동시에 펼치지 않습니다.

```text
Mobile tabs:
Tree | Edit | Search | Info
```

데스크톱에서는 `FileTreePanel`, `EditorPane`, `InspectorPanel`을 동시에 볼 수 있습니다.

## 핵심 컴포넌트

### AppShell

역할:

- 인증 상태 확인
- 현재 workspace 상태 로드
- 패널 layout 관리
- offline/online 상태 표시

상태:

- `activePath`
- `activePanel`
- `dirtyFiles`
- `syncStatus`

### FileTreePanel

역할:

- `GET /api/tree` 결과 렌더링
- 디렉터리 접기/펼치기
- 파일 생성, 폴더 생성, rename, move, delete
- 모바일에서 빠른 note capture 진입점 제공

설계 기준:

- 터치 target은 최소 44px 높이를 유지합니다.
- rename과 delete는 즉시 실행하지 않고 확인 단계를 둡니다.
- drag and drop은 데스크톱 우선 기능으로 두고, 모바일은 action sheet를 사용합니다.

### EditorPane

역할:

- Markdown 편집
- 저장 상태 표시
- hash 기반 충돌 감지
- preview 전환
- preview code block 복사

후보 기술:

- CodeMirror 6
- Markdown parser는 preview 전용으로 사용
- B07은 명시적 저장과 `Ctrl/Cmd+S`로 `PUT /api/files/{path}` 호출
- B08은 IndexedDB browser draft recovery와 remote-change conflict 격리 제공
- autosave debounce는 Korean IME와 mobile background 성능을 별도 검증한 후 결정

저장 상태:

```text
clean
dirty
saving
conflict
error
```

충돌이 발생하면 현재 입력 내용과 서버 최신 내용을 모두 보존합니다. 자동 overwrite는 하지 않습니다.

### SearchPanel

역할:

- 전체 텍스트 검색
- path, tag, heading 필터
- 최근 검색어 표시
- 검색 결과에서 editor로 이동

검색 결과는 path, title, snippet, modified time을 보여줍니다. 모바일에서는 snippet보다 path와 제목을 우선합니다.

### InspectorPanel

역할:

- frontmatter 표시
- backlinks
- outgoing links
- tags
- file metadata

MVP에서는 read-only로 시작합니다. frontmatter 편집 UI는 Markdown 본문과 충돌할 수 있으므로 별도 설계 후 추가합니다.

### CommandPalette

역할:

- 파일 열기
- 새 노트
- 검색
- Git backup
- reindex

모바일에서는 command palette보다 bottom sheet 형태가 적합합니다.

## 모바일 UX 기준

- 첫 화면에서 최근 파일 또는 파일 트리를 즉시 보여줍니다.
- 새 노트 생성은 두 번 이하의 터치로 가능해야 합니다.
- editor는 화면 폭 전체를 사용합니다.
- toolbar는 키보드가 올라온 상태에서도 접근 가능해야 합니다.
- 긴 파일명은 middle ellipsis로 줄입니다.
- 저장 실패와 충돌은 toast만으로 끝내지 않고 복구 action을 제공합니다.

## 상태 관리

서버 상태와 UI 상태를 분리합니다.

```text
Server state:
- tree
- file content
- search result
- metadata

Client state:
- open panels
- expanded directories
- editor draft
- last active path
- theme
```

서버 상태는 query cache로 관리하고, editor draft는 별도 local state로 관리합니다. 저장 중 실패해도 사용자의 입력을 잃지 않기 위해서입니다.

## 접근성

- 모든 icon button은 accessible label을 가져야 합니다.
- 키보드만으로 tree와 editor 이동이 가능해야 합니다.
- 색상만으로 저장 상태를 표현하지 않습니다.
- 모바일 터치 target과 desktop keyboard shortcut을 모두 고려합니다.

## 대안

- Native app: 모바일 UX는 좋지만 배포와 AI filesystem 접근성이 떨어집니다.
- Desktop-first web editor: PC 편집은 좋지만 Many Notes 수준의 모바일 사용성을 달성하기 어렵습니다.
- 기존 note UI fork: 초기 화면은 빠르지만 filesystem-first와 충돌하는 상태 모델을 계속 끌고 가게 됩니다.

## 운영 시 고려사항

- PWA cache가 오래된 API schema를 잡고 있을 수 있으므로 version endpoint가 필요합니다.
- 대용량 vault에서는 tree 전체 로딩 대신 lazy loading이 필요합니다.
- 모바일 브라우저 background 상태에서 autosave가 중단될 수 있습니다.
- 오프라인 편집은 별도 conflict queue 설계 전까지 MVP 범위에서 제외합니다.

## Foundation Contract

- B01 구현 기준은 [B01 Vue 3 PWA Skeleton Plan](b01-pwa-skeleton-plan.md)을 따릅니다.
- B02 구현 기준은 [B02 Responsive App Shell Plan](b02-responsive-app-shell-plan.md)을 따릅니다.
- B03 구현 기준은 [B03 Tree State Model Plan](b03-tree-state-model-plan.md)을 따릅니다.
- B04 구현 기준은 [B04 Lazy Tree UI Plan](b04-lazy-tree-ui-plan.md)을 따릅니다.
- B05 구현 기준은 [B05 Open File Flow Plan](b05-open-file-flow-plan.md)을 따릅니다.
- PWA update는 editor draft 보호를 위해 자동 reload 대신 사용자 확인 prompt를 사용합니다.
- B01과 B02의 styling은 CSS custom properties와 component-scoped CSS로 시작합니다.
- Desktop panel preference만 local storage에 보존하며 mobile drawer 상태는 일시 상태로 유지합니다.
- Tree API response는 runtime validation 후 canonical relative path 기반 client projection으로 관리합니다.
- Tree UI는 visible node projection과 roving tabindex를 사용하며 file open은 B05에서 연결합니다.
- 현재 document URL은 `/files/:path`이며 route가 Markdown read와 tree selection의 Source of Truth입니다.
