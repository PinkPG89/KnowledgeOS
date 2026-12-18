# KnowledgeOS 개발 인수인계

2026-12-18 구현 기준 소스는 `6f2fe7a` (Galaxy 앱), 선행 커밋 `3a89335` (링크·Vault 정리·Object/AI) 및 `75e5a97` (Mac 편집·Ink 계약)이다. 새 작업을 시작할 때 `git status --short --branch`와 `git log -1 --oneline`으로 현재 상태를 확인한다. 작업 우선순위와 체크 상태는 [TODO](../TODO.md), 제품의 전체 순서는 [로드맵](roadmap.md)을 따른다. 새 Local-first 기능은 [아키텍처](architecture.md) 및 [데이터 모델과 동기화 계약](data-model.md)부터 확인한다.

## 구현과 검증 기준선

| 영역 | 기준 커밋에서 확인한 상태 | 검증 범위 |
| --- | --- | --- |
| 웹 Markdown | React PWA와 Axum 파일·트리·검색 API, 계정별 폴더 권한, `base_hash` 충돌 처리 및 IndexedDB 초안 복구가 연결되어 있다. | 합성 Vault와 루프백 HTTPS의 Chromium에서 생성·저장·재열람·검색, 권한 차단, `409` 후 디스크 파일과 초안 보존을 확인한 기록이 있다. |
| macOS | Rust·egui 앱에 폴더 탐색, 검색, `.md` 생성·편집·저장·초안 복구와 상대 링크·`[[wikilink]]`·제목 앵커·동명 노트 선택·백링크·PNG/PDF 첨부 열람이 연결되어 있다. 현재 앱의 HTTP 연결은 리터럴 루프백 주소를 받는다. | Mac mini arm64에서 편집·저장·초안 복구 및 `.app` 패키징을 검증했다. 2026-12-18 Linux x86_64에서 링크·동명 선택·백링크·첨부 백엔드 API(`metadata`, `attachments`)와 앱 단위 테스트 12건·라이브 Axum 통합 테스트 2건·Clippy·fmt를 검증했다. 폴더 생성·이동·휴지통 API와 Mac 앱 연결도 후속 구현했다. Mac mini 실기기 UI 및 arm64 `.app` 패키징 확인이 남아 있다. |
| Object와 AI | 파일 기반 `ObjectStore`·`BlobStore`와 `PostgreSQL`(`PgObjectStorage`)을 연결해 `POST /api/objects/ink`, `GET /api/objects`, `GET /api/objects/{id}`, `GET /api/objects/{id}/blobs/{blob_id}`, `POST /api/objects/reconcile`와 `POST /api/ai/drafts`, `POST /api/ai/drafts/accept`를 구현했고 React 웹에 `ObjectsPanel`·`AiDraftPanel`을 연결했다. | 격리 `postgres:18.7-alpine`과 실기동 Axum에서 합성 Ink 게시, 동일 `Idempotency-Key` 재전송 중복 방지(`replayed: true`/`409`), 권한 차단, `pg_dump`·원본 파일 별도 경로 복구(`reconcile`)와 AI 근거 초안·채택·재검색, React Vitest 117건·PWA 빌드를 검증했다. |
| Galaxy | `apps/galaxy/ink-contract`(encoder/decoder + UUIDv7)와 Jetpack Compose + Jetpack Ink 1.0.0 Android 앱(`apps/galaxy/app/`: S펜 캡처, 손바닥 오입력 필터, 펜·형광펜·whole-stroke 지우개·Undo/Redo, 오프라인 원자 저장·복원, `POST /api/objects/ink` 멱등 동기화) 및 React 웹 Ink v1 프리뷰 정렬을 구현했다. | Linux x86_64 Docker(`knowledgeos-android-builder:local`, Android SDK 35)에서 `ink-contract:verifyInkFixture`, `:app:testDebugUnitTest`(7건), `:app:assembleDebug`(`app-debug.apk`)를 통과했다. 실기기 Galaxy Tab에서의 S펜 입력 체감, 손바닥 차단, 비행기 모드 강제 종료 복구와 교차 기기 동기화는 후속 실기기 검증이다. |
| 내장 MCP | 기동 모드, Axum 라우터, 도구 등록·호출 경로가 연결되어 있지 않다. | [내장 MCP](#내장-mcp)의 계획 및 완료 기준을 참고한다. |

기존 실행 명령과 상세 테스트 기록은 [개발 안내](development.md), 실제 Vault로 전환하기 전의 확인 항목은 [호스팅 완료 조건](hosting-redesign.md#phase-0-완료-조건)과 [Obsidian 전환 계획](obsidian-vault-migration-plan.md)을 참고한다. 개발과 리허설에는 합성 Vault 또는 승인된 사본을 사용한다.

## Local-first 및 Windows 확장 진입점

| 책임 | 재사용할 현재 진입점 | 현재 제약과 첫 검증 |
| --- | --- | --- |
| 데스크톱 | [Cargo.toml](../apps/macos/Cargo.toml), [main.rs](../apps/macos/src/main.rs), [app.rs](../apps/macos/src/app.rs), [workspace.rs](../apps/macos/src/workspace.rs), [api.rs](../apps/macos/src/api.rs) | eframe/egui, loopback HTTP, demo Vault 및 기존 API. 실제 Vault의 로컬 코어 시작·로컬 계정·프로세스 복구를 구현하고 Windows의 빌드/런타임을 검증한다. |
| OS별 저장·첨부·패키징 | [drafts.rs](../apps/macos/src/drafts.rs), [attachments.rs](../apps/macos/src/attachments.rs), [package-macos.sh](../scripts/package-macos.sh) | 현재 Mac 경로와 Unix viewer. Windows 데이터 경로, viewer, OS ACL 및 패키지 검증이 필요하다. |
| 코어 및 state | [backend main](../backend/src/main.rs), [AppConfig](../backend/src/config.rs), [AppState](../backend/src/state.rs), [라우터](../backend/src/api/mod.rs) | 현재 별도 실행 가능한 Axum·SQLite 검색. PostgreSQL 없이는 Object 저장소가 비활성화된다. 로컬 프로세스의 OS 사용자에 바인딩된 IPC·인증과 SQLite Object 어댑터를 설계대로 연결한다. |
| 변경 및 경로 | [Markdown writer](../backend/src/infrastructure/markdown_writer.rs), [Vault 정리](../backend/src/infrastructure/vault_ops.rs), [경로 domain](../backend/src/domain/path.rs), [Vault root](../backend/src/infrastructure/vault.rs) | 실제 파일 작업과 base hash를 유지하며 영속 identity·journal·outbox와 외부 변경 수집을 연결한다. |
| Object | [ObjectStore](../backend/src/infrastructure/object_store.rs), [BlobStore](../backend/src/infrastructure/blob_store.rs), [PgObjectStorage](../backend/src/infrastructure/object_pg.rs), [Object API](../backend/src/api/objects.rs) | revision 1 최초 게시, read, reconcile. 기존 Object 갱신과 양방향 동기화는 미구현이다. |
| Galaxy | [앱 프로젝트](../apps/galaxy/app/), [LocalInkRepository](../apps/galaxy/app/src/main/kotlin/dev/pinkpg/knowledgeos/galaxy/storage/LocalInkRepository.kt), [KnowledgeOsSyncClient](../apps/galaxy/app/src/main/kotlin/dev/pinkpg/knowledgeos/galaxy/sync/KnowledgeOsSyncClient.kt) | 단일 페이지 원자 저장과 사용자 실행형 최초 게시. 다중 노트·pull·영속 재전송·conflict는 후속이다. |
| 웹 | [React Workspace](../frontend/src/react/workspace/), [draft repository](../frontend/src/services/draftRepository.ts), [PWA 설정](../frontend/vite.config.ts) | offline shell과 초안, 온라인 session/API. 선택 자료의 보관·로컬 검색 및 공통 동기화를 구현한다. |

## 다음 작업

1. Mac mini와 Galaxy Tab 실기기 잔여 검증은 [TODO 1단계](../TODO.md#1-기존-구현검증)를 적용한다. Mac의 로컬 HTTPS 사본 연결은 원격 HTTPS 전송 추가 및 호스팅 리허설 단계에서 확인한다.
2. 로컬 독립형 실행과 Windows x86_64 이식을 작은 수직 기능으로 시작한다. 현재 데스크톱의 로컬 API 및 합성 Vault 테스트를 재사용해 실제 로컬 Vault 생성·저장·검색·재시작을 중앙 서버와 네트워크 없이 실행한다. OS별 플랫폼 코드 및 패키징은 이 경계에서 추가한다.
3. 문서/첨부/폴더 identity, 복구 journal, outbox와 중앙 확정 변경 로그를 순서대로 검증한다. 첫 기기 양방향 동기화 대상은 합성 Portable Markdown Vault다. Object/Ink의 최초 게시 회귀를 유지하면서 업데이트·다운로드 및 Galaxy·PWA를 연결한다.
4. 운영 Vault 사본 전환, 내장 MCP, Secure 복제 및 고급 필기는 [로드맵](roadmap.md)과 각 계약의 완료 기준을 따른다.

## 내장 MCP

### 현재 코드와 첫 범위

- [백엔드 진입점](../backend/src/main.rs)은 Axum HTTP와 Native 세션 IPC를 시작한다. [라우터](../backend/src/api/mod.rs)와 [의존성](../backend/Cargo.toml)에는 MCP 서버 연결이 없다. 원격 AI 어댑터는 [E02](incremental-implementation-plan.md#e02-remote-ai-read-adapter)에 `Deferred`로 기록되어 있다.
- 착수 시 사용할 MCP 클라이언트 하나와 실행 형태를 정한다. 원격 클라이언트가 첫 대상이면 기존 Rust/Axum 프로세스의 Streamable HTTP 경로를 우선 검토한다. 로컬 클라이언트가 하위 프로세스를 실행하는 요구라면 `stdio`를 검토한다. 클라이언트와 SDK가 함께 지원하는 프로토콜 버전 하나를 정하고 실제 연결에 사용한 버전을 기록한다. `2026-07-28`은 `server/discover` 기반이고 이전 세대는 `initialize` 기반이므로 테스트 흐름도 버전에 맞춘다. [MCP 전송](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports) · [MCP 버전 호환성](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning)
- 첫 범위는 합성 **Portable Vault의 Markdown 읽기 두 가지**다. `search`는 질의로 허용된 노트의 참조와 표시 정보를 반환한다. `fetch`는 그 참조를 받아 허용된 Markdown 문서와 인용에 필요한 식별 정보를 반환한다. 입력·출력 스키마와 응답 상한은 대상 클라이언트에 맞춰 확정한다. 원격 쓰기는 [E03](incremental-implementation-plan.md#e03-controlled-remote-write), Secure Vault와 외부 AI 원본 전달은 [Secure RAG 설계](secure-rag-architecture-decision.md#구현-순서)의 후속 범위다. [MCP 도구 규격](https://modelcontextprotocol.io/specification/2026-07-28/server/tools)

### 구현 순서

1. 기존 [검색 핸들러](../backend/src/api/search.rs), [파일 핸들러](../backend/src/api/files.rs)와 [폴더 권한 정책](../backend/src/application/web_access/permissions.rs)을 읽는다. REST와 MCP가 같은 권한 판정과 저장소 검증을 쓰도록 필요한 읽기 로직만 공유한다. 검색은 인덱스 질의에 계정 범위를 적용하고, `fetch`는 참조를 받았을 때 다시 계정의 폴더 권한을 확인한다. 호출자가 전달한 경로나 검색 prefix는 인증된 권한 안에서 해석한다.
2. 인증된 MCP 호출자를 Vault의 읽기 범위에 매핑한다. 현재 [웹 세션](../backend/src/api/web_session.rs)은 브라우저 쿠키를 사용한다. HTTP 클라이언트에 적용할 인증, 토큰 검증과 Origin 처리는 선택한 전송 규격과 대상 클라이언트에 맞춰 정한다. 인증 정보와 문서 원문을 테스트 로그나 예제 설정에 남기지 않는다. [MCP HTTP 인증](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization)
3. 선택한 서버 경로에서 클라이언트 연결과 `tools/list`·`tools/call`을 구현하고 `search`·`fetch`를 연결한다. 합성 Vault에서 실제 대상 클라이언트로 호출한 뒤 [API 문서](api.md)에 확정된 전송 방식, 실행 방법과 도구 계약을 추가한다.

### 완료 기준

| 검증 | 합성 Vault에서 확인할 결과 |
| --- | --- |
| 실제 클라이언트 연결 | 기록한 프로토콜 버전으로 연결하고 두 읽기 도구를 조회한다. 한글 질의의 결과 참조를 `fetch`로 넘기면 기대한 Markdown과 인용 참조가 반환된다. |
| 인증 및 폴더 권한 | 권한이 다른 두 계정을 사용한다. 미인증·잘못된 인증, 범위 밖 prefix, 다른 계정의 문서 참조를 보내도 문서 경로·제목·본문이 노출되지 않는다. |
| 입력 및 응답 경계 | 잘못된 도구·입력, 유효하지 않은 상대 경로, 크기 제한을 초과한 요청·문서에서 계약에 맞는 오류 또는 명시된 제한 처리가 이뤄진다. 기존 canonical path와 Vault 경계 검증을 통과한 문서만 읽는다. |
| 기존 기능 회귀 | REST의 읽기·검색·폴더 권한과 웹 편집자의 저장·`409`·로그아웃 동작이 기존 계약 테스트를 통과한다. MCP 도구 호출 전후의 Vault 파일 내용이 일치한다. |

## 검증 명령과 인계 기록

저장소 루트의 [개발 안내](development.md#로컬-실행)로 임시 Vault와 계정을 준비한다. MCP와 백엔드 읽기 변경의 기존 회귀 확인에는 아래 명령을 사용하고, 새 MCP 통합 테스트를 추가한 뒤 전체 백엔드 테스트와 정적 검사를 실행한다. Mac 기능은 [Mac mini 실행·패키징 절차](development.md#macos-데스크톱-앱), Galaxy는 [Ink fixture와 실기기 기준](ink-knowledge-object-prototype-plan.md#단계별-구현)을 따른다.

```bash
cargo test --locked --manifest-path backend/Cargo.toml --test web_access_contract
cargo test --locked --manifest-path backend/Cargo.toml
cargo fmt --manifest-path backend/Cargo.toml --all -- --check
cargo clippy --locked --manifest-path backend/Cargo.toml --all-targets -- -D warnings
```

후속 Agent는 완료한 작업과 기준 커밋, 변경 파일, 합성 fixture 또는 실기기 환경, 실행 명령과 결과, 남은 확인 사항을 기록한다. MCP 작업은 대상 클라이언트와 버전, 전송 방식과 프로토콜 버전도 기록한다. [TODO](../TODO.md)의 작업은 해당 완료 기준을 실제로 확인한 뒤 체크한다.
