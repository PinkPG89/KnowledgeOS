# Directory Structure

- 상태: Accepted
- 최종 갱신: 2026-12-18

## 결론

KnowledgeOS는 앱 코드, Portable Markdown 원본, 서버 상태를 분리합니다. 공통 코어는 `backend/`, 웹은 `frontend/`, 기기 앱은 `apps/`에 있고, 활성 Markdown Vault와 서버 상태는 각각 환경 변수로 지정합니다. Knowledge Object의 manifest와 원본 blob은 해당 저장소 모듈이 관리합니다.

## 선택 이유

AI Agent, CLI, Git, 백업 도구가 같은 Markdown 파일을 직접 다루려면 원본 위치가 명확해야 합니다. `knowledge/`를 단일 vault로 고정하면 다른 편집기로 Markdown을 열고 검색 인덱스를 재생성할 수 있다. Vault identity, key metadata 및 동기화의 영속 상태는 원본과 함께 보존한다.

## 루트 디렉터리

```text
KnowledgeOS/
├── apps/
│   ├── macos/       # 현재 Rust/egui 데스크톱
│   └── galaxy/      # Kotlin/Compose/Jetpack Ink
├── backend/         # Rust/Axum, 데이터 정책, 저장소 연동
├── compose.yaml     # 로컬 backend 컨테이너
├── docker/          # 이미지 빌드, 프록시, smoke test
├── docs/            # Architecture and implementation notes
├── frontend/        # React/TypeScript PWA 및 Vue 비교 테스트
├── knowledge/       # 기본 Markdown Vault 위치
└── scripts/         # 저장소 작업에 필요한 스크립트
```

운영 환경에서는 `knowledge/`를 별도 volume으로 마운트합니다. 앱 배포와 사용자 데이터 백업 주기를 분리하기 위해서입니다.

## Backend 모듈

| 경로 | 책임 |
| --- | --- |
| [`backend/src/main.rs`](../backend/src/main.rs) · [`state.rs`](../backend/src/state.rs) | 설정을 읽고 활성 Vault, Markdown 저장소, 검색 인덱스와 웹·Native 세션을 조립합니다. |
| [`backend/src/api/`](../backend/src/api/) | Axum 라우팅, 요청 추출, 쿠키·origin 확인, JSON과 HTTP 오류 변환을 담당합니다. 파일·트리·검색 handler는 인증된 요청을 받습니다. |
| [`backend/src/application/`](../backend/src/application/) | Markdown 쓰기와 인덱스 갱신, 키 작업, 근거 조회의 실행 흐름을 묶습니다. |
| [`backend/src/application/web_access/`](../backend/src/application/web_access/) | `accounts.rs`는 계정 설정과 로그인 키 확인, `permissions.rs`는 역할과 파일·트리·검색 범위, `sessions.rs`는 세션 발급·갱신·만료·폐기를 맡습니다. HTTP 응답과 쿠키는 [`api/web_session.rs`](../backend/src/api/web_session.rs)에서 구성합니다. |
| [`backend/src/domain/`](../backend/src/domain/) | 정규화 경로, Markdown·Knowledge Object 모델, 키·근거 정책처럼 저장소나 HTTP와 독립적인 데이터 규칙을 정의합니다. |
| [`backend/src/infrastructure/`](../backend/src/infrastructure/) | 파일시스템, SQLite, blob·manifest, OS keyring, Native IPC를 구현합니다. |
| [`backend/tests/`](../backend/tests/) | Axum의 파일·트리·검색·웹 세션 계약, 저장소와 인덱스의 기동·복구 흐름을 검증합니다. |

웹 로그인이나 쿠키 정책을 바꿀 때는 HTTP adapter에서 응답을 결정하고, 로그인 자격·세션 수명·Vault 범위는 `application/web_access/`에서 확인합니다. PostgreSQL을 연결할 때는 데이터 저장을 `infrastructure/`에서 구현하고, Object 게시·revision 처리를 `application/`에서 조립합니다. [서버와 저장소 경계](hosting-redesign.md#서버와-저장소-경계)

## 공통 데스크톱 전환 (설계)

`apps/macos/`를 검증된 플랫폼 중립 코드와 OS별 패키징으로 정리하고 필요 시 `apps/desktop/`으로 이동한다. 실제 경로 이동 시 스크립트·테스트·사용 문서의 기존 참조도 함께 갱신한다. 로컬 코어는 `backend/`의 같은 실행 파일 및 application 정책을 사용한다. 로컬과 중앙의 파일/DB 저장 어댑터는 기존 `infrastructure/` 영역에서 구현한다.

사용자 데이터는 독립적으로 선택한 Vault root와 OS별 사용자 데이터 디렉터리에 둔다. macOS는 Application Support, Windows는 LocalAppData, Linux는 XDG data/state 위치를 사용한다. 실제 사용자 Vault root와 state root는 명시적으로 연결하고 한 로컬 root에 여러 writer가 붙지 않도록 한다. 현재 OS별 지원 및 IPC 조건은 [데스크톱 설계](architecture.md#데스크톱-공통-구조)를 따른다.

## Frontend 모듈

| 경로 | 책임 |
| --- | --- |
| [`frontend/src/react/main.tsx`](../frontend/src/react/main.tsx) · [`route.ts`](../frontend/src/react/route.ts) | Vite에서 React를 시작하고 `/files/…` 딥링크와 문서 경로를 연결합니다. |
| [`react/workspace/`](../frontend/src/react/workspace/) | 로그인 진입점, 작업공간 레이아웃, 문서 이동과 PWA 상태를 담당합니다. |
| [`react/session/`](../frontend/src/react/session/) | 로그인·로그아웃, 탭 간 세션 상태 확인, 계정에 묶인 Markdown·트리·검색 요청을 관리합니다. |
| [`react/navigation/`](../frontend/src/react/navigation/) | 파일 트리, 문서 생성과 검색을 제공합니다. |
| [`react/document/`](../frontend/src/react/document/) | Markdown 읽기·편집·저장, 미리보기, 브라우저 초안 복구를 처리합니다. |
| [`frontend/src/services/`](../frontend/src/services/) · [`models/`](../frontend/src/models/) · [`utils/`](../frontend/src/utils/) | HTTP 응답 검증, IndexedDB, Markdown 렌더러와 공통 데이터 형식을 제공합니다. |

Vue 진입점과 관련 컴포넌트·스토어는 전환 비교에 사용합니다. PWA 제품 번들은 `index.html`에서 React 진입점을 불러옵니다. [화면 구성](frontend-components.md)

## `knowledge/` 구조

초기 권장 구조는 강제 스키마가 아니라 기본 프리셋입니다.

```text
knowledge/
├── _attachments/
├── _templates/
├── _trash/
├── ai/
├── daily/
├── inbox/
├── projects/
└── references/
```

- `_attachments/`: 문서 공통 첨부파일 저장소입니다.
- `_templates/`: daily note, project note 같은 Markdown template을 둡니다.
- `_trash/`: 삭제된 파일을 날짜별로 이동합니다.
- `ai/`: AI 도구, 모델, 활용법에 관한 사용자 지식 문서를 선택적으로 분류합니다. 애플리케이션 adapter가 아닙니다.
- `daily/`: `YYYY-MM-DD.md` 형식의 일일 노트입니다.
- `inbox/`: 모바일에서 빠르게 캡처한 임시 노트입니다.
- `projects/`: 장기 작업과 제품 설계를 프로젝트별로 둡니다.
- `references/`: 외부 문서 요약, 링크, 연구 자료를 둡니다.

## 첨부파일 정책

첨부파일은 두 가지 위치를 허용합니다.

```text
knowledge/_attachments/{yyyy}/{filename}
knowledge/projects/knowledgeos/_attachments/{filename}
```

공유 가능성이 큰 이미지는 전역 `_attachments/`에 두고, 특정 문서에 강하게 종속된 파일은 같은 디렉터리의 `_attachments/`에 둡니다.

Markdown에서는 상대 경로를 우선합니다.

```markdown
![architecture](./_attachments/architecture.png)
![screenshot](../../_attachments/2026/mobile-editor.png)
```

## 서버 상태와 설정

사용자 지식과 앱 설정은 분리합니다.

```text
KnowledgeOS/
├── .knowledgeos/
│   ├── index.sqlite
│   ├── vault-identity.json
│   ├── key-metadata.sqlite
│   ├── vault-identity.lock
│   └── keyring-write.lock
└── knowledge/
```

Backend는 `KNOWLEDGEOS_STATE_ROOT`와 `KNOWLEDGEOS_KNOWLEDGE_ROOT`로 두 위치를 각각 받습니다. 로컬 Compose는 `/data/state`와 `/data/knowledge`에 별도 bind mount를 사용합니다.

- `index.sqlite`는 Markdown에서 재생성할 수 있는 FTS5 검색 인덱스입니다.
- `vault-identity.json`과 `key-metadata.sqlite`는 Vault 식별자, 키 상태와 작업 이력을 보존합니다. 해당 어댑터는 동기화에 lock 파일을 사용합니다.
- 계정 설정은 `KNOWLEDGEOS_WEB_ACCOUNTS_FILE`에 지정한 Vault 외부 JSON에서 읽습니다. 로그인 키 digest와 폴더 권한은 이 파일에, 발급한 웹 세션은 프로세스 메모리에 둡니다.

Local-first 확장에서는 이 state root에 로컬 동기화의 SQLite 영속 상태, 미전송 작업·복구 journal·충돌 자료를 추가한다. 중앙에는 PostgreSQL의 확정 상태 및 변경 기록과 해당 원본 파일을 둔다. 실제 파일명과 DB migration은 구현 시 확정한다. [데이터 모델](data-model.md)

서버 상태에는 재생성 가능한 인덱스와 복구에 필요한 키 메타데이터가 함께 있습니다. 복구 범위는 [Git 백업 정책](git-backup.md)과 [키 수명주기 설계](secure-key-lifecycle-plan.md)를 확인합니다.

## 파일명 규칙

- 자동화가 많은 문서는 `kebab-case.md`를 권장합니다.
- 사람이 주로 다루는 문서는 한글 파일명을 허용합니다.
- 날짜 문서는 `YYYY-MM-DD.md`를 사용합니다.
- 디렉터리명은 복수형보다 도메인 의미를 우선합니다.

예시:

```text
projects/knowledgeos/api-design.md
daily/2026-07-11.md
references/filesystem-security.md
```

## 운영 고려사항

- `knowledge/`는 반드시 별도 장치 또는 offsite backup 대상입니다.
- `.knowledgeos/index.sqlite`는 backup 대상이 아니어도 됩니다.
- 대량 변경 전에는 Git snapshot 또는 tar snapshot을 남깁니다.
- application source repository와 사용자 Vault repository는 분리합니다.
- 같은 disk의 local Git commit은 version history이며 장치 장애 backup이 아닙니다.
- 외부 편집기와 AI가 동시에 파일을 바꿀 수 있으므로 저장 API는 hash 기반 충돌 감지를 사용합니다.
- `_trash/`도 용량 제한과 보존 기간 정책이 필요합니다.

## 대안

- Flat folder: 구현은 단순하지만 프로젝트와 지식의 계층 구조 표현이 약합니다.
- DB 중심 구조: 검색과 모바일 상태 관리는 쉽지만 AI 직접 접근성과 복구성이 떨어집니다.
- Git repository 자체를 root로 사용: 감사 추적은 좋지만 모바일 UX와 충돌 해결이 복잡해집니다.
