# KnowledgeOS TODO

제품은 **Local-first 및 공통 macOS·Windows·Linux 데스크톱** 방향으로 확장한다. 현재 실행 기준과 작업 진입점은 [개발 가이드](docs/guides/development.md), 설계는 [아키텍처](docs/architecture/overview.md)와 [데이터·동기화 계약](docs/architecture/data-and-sync.md), 단계별 완료 조건은 [로드맵](docs/product/roadmap.md)을 따른다. 체크는 소스 구현 및 해당 검증을 실제 확인한 항목에만 적용한다.

## 최우선 · Windows와 macOS 데스크톱 모드 검증

2026-12-26 기준 `main` · `8cfb8ca`. Windows x86_64와 macOS arm64에서 독립형 로컬 Vault를 먼저 검증하고 서버 연결과 두 기기 간 동기화를 이어서 확인한다. Linux 데스크톱·PWA·Galaxy·산출물 개선은 후순위다. [8절의 데이터 보존 문제](#readiness)가 남아 있으므로 합성 Vault 또는 사본을 사용한다.

### 1단계 · 빌드와 패키지

- [ ] **Windows CI 복구.** [Windows 실행 로그](https://github.com/PinkPG89/KnowledgeOS/actions/runs/51910409423/job/160494149033)에서 백엔드 단위 테스트 225건 통과, 1건 실패. `backend/src/infrastructure/markdown.rs:363`의 `directory.md` 디렉터리 읽기 결과가 `NotRegularFile`과 다르다. 파일 열기 실패와 대상 유형 판정 순서를 점검하고 디렉터리·누락·잘못된 UTF-8 회귀 및 전체 통합 테스트를 통과시킨다.
- [ ] **macOS CI 복구.** [Mac 실행 로그](https://github.com/PinkPG89/KnowledgeOS/actions/runs/51910409423/job/160494149419)에서 백엔드 포맷 검사 실패를 확인했고 Mac mini에서도 재현했다. 두 OS 모두 백엔드·앱 각각의 fmt와 clippy 실패가 CI에 반영되도록 하고 테스트와 패키징까지 확인한다.
- [x] **Windows 교차 검사.** Mac에서 `cargo check --locked --target x86_64-pc-windows-msvc --all-targets`로 데스크톱 검사 통과. 백엔드는 Windows용 C 헤더 부재로 번들 SQLite 빌드가 실패해 `LIBSQLITE3_SYS_USE_PKG_CONFIG=1`로 Rust 검사만 통과했다(경고 있음).
- [ ] **Windows ZIP.** Windows에서 `scripts/package-windows.ps1` 실행 후 한글·공백 경로에 풀고 개발 도구와 별도 서버 없이 `KnowledgeOS.exe`가 동봉 백엔드를 기동·종료하는지 확인한다.
- [x] **macOS 앱.** Mac mini에서 `scripts/package-macos.sh`로 arm64 릴리스 패키징과 로컬 서명 검증을 통과했다. `KNOWLEDGEOS_BACKEND_BIN`을 번들 백엔드로 지정한 데스크톱 테스트 23건이 통과했다. 실제 앱을 `--vault`로 열어 로컬 단독 표시와 `한글 Vault/첫 노트.md`의 한글 본문 렌더링을 확인했다.

### 2단계 · 실기기별 독립 실행

- [x] **데스크톱 UI 1차 정리** (2026-12-26, 8cfb8ca 기반 로컬 변경). macOS·Windows 시스템 폴더 선택, 한 줄 입력 왼쪽·세로 중앙 정렬, 32pt 기본 버튼과 기능별 메뉴를 적용했다. Mac mini에서 폴더 선택 창 및 1160×740·700×520pt 테스트 렌더링을 확인했다. 새 arm64 번들의 백엔드로 25건 통과, desktop fmt·Clippy와 Windows MSVC 대상 cargo check 통과.
- [ ] **Windows 실제 화면**에서 폴더 선택·취소·한글 경로 재열기와 배율별 버튼 잘림, 두 OS에서 폴더 및 노트 메뉴의 이동·복사·휴지통 동작을 확인한다.

동일한 합성 자료로 중앙 서버 없이 첫 실행 → Vault 선택 → 한글 IME 작성·검색·저장 → 종료·재열람 → 링크·PNG·PDF 열기 → 이동·휴지통 복원 → 외부 편집 충돌·초안 복구·중복 실행 방지를 확인한다. 원본과 복원본을 대조하고 OS별로 증거를 남긴다.

- [ ] Windows에서 Ctrl+N/S/F, 배율 변경, NTFS 권한과 한글 첨부 경로를 포함해 위 절차를 완료한다.
- [ ] macOS에서 ⌘N/S/F, 창 너비 700·1160pt, Finder 실행과 재시작을 포함해 위 절차를 완료한다.

### 3단계 · 서버 연결과 교차 검증

- [ ] 두 OS에서 독립 실행과 서버 연결 전환, 계정별 권한과 초안 격리를 확인한다. 8절의 페이지 누락을 먼저 검증하고 101·250개 자료, 양쪽 오프라인 수정, 재연결·충돌 해결·재시작 후 ID·revision·원본 hash를 대조한다.

**Codex·Antigravity CLI 인계** — 공유 기억 후속 작업은 [7절](#shared-memory-handoff)을 참고한다.

## 1. 기존 구현·검증

- [x] **서버 후보와 스택 결정.** Librarium 동시 저장 부적합, SilverBullet 3.0.1 격리 검증 및 로컬 HTTPS 검증 후 단일 Rust/Axum·PostgreSQL·React를 제품으로 결정했다. 결정 근거는 [ADR-011](docs/architecture/decisions.md#adr-011-단일-axum-백엔드와-postgresql을-사용한다)에 보존했다.
- [x] **웹 Markdown.** 합성 Vault Chromium에서 한글 파일 생성·편집·저장·재열람·검색, 외부 수정의 `409` 충돌, 권한 차단·계정별 IndexedDB 복구와 순수 React PWA 전환(Vue 제거)을 확인했다. [개발 가이드](docs/guides/development.md#로컬-실행)
- [x] **Mac Markdown 앱.** Mac mini arm64에서 폴더 탐색·한글 검색·편집·저장·재열람·권한·`409`·재실행 초안 복구, 1160pt/700pt UI 및 릴리스 `.app` 패키징을 검증했다. 합성 Obsidian Vault의 노트·PNG·PDF·Canvas·Bases 등 파일 8개 복제 원문도 대조했다. [데스크톱 검증](docs/guides/development.md#데스크톱-앱-macos--windows--linux) · [전환 리허설](docs/guides/obsidian-migration.md)
- [x] **Mac 링크·첨부·Vault 정리 구현.** 상대 링크·wikilink·앵커·동명 선택·백링크·PNG/PDF, 폴더 생성·이동 및 링크 갱신·휴지통 복원의 서버 API와 앱 연결을 구현·자동 검증했다.
- [ ] **Mac 실기기 회귀.** 링크·동명 선택·첨부·폴더 정리·휴지통 복원을 Mac mini에서 실행하고 arm64 `.app`을 패키징한다.
- [x] **PostgreSQL Object API와 AI.** 격리 `postgres:18.7-alpine` 및 Axum에서 Ink 최초 게시·멱등 재전송·권한·원본과 DB 격리 복구 및 React 열람, 권한 기반 AI 근거 초안·채택·재검색을 검증했다. [Object 저장 계약](docs/specs/object-storage.md)
- [x] **Galaxy 필기 구현.** Kotlin/Rust I00 fixture, Jetpack Ink 1.0.0 단일 페이지 필기·지우개·Undo/Redo·오프라인 원자 저장·복원, debug/release cleartext 분리와 사용자 실행형 Ink 게시·동일 키 재전송을 단위 테스트 및 APK로 검증했다. [Galaxy 빌드](docs/guides/development.md#galaxy-android-앱-로컬--docker-빌드)
- [ ] **Galaxy 실기기.** S펜 반응·팜 리젝션, 비행기 모드 및 강제 종료 뒤 획 복원, 현재 게시 API와 서버/React 원본 재열람을 확인한다. [품질 기준](docs/product/vision.md#삼성-노트-대체-완료-기준)

## 2. Local-first 공통 데스크톱

- [x] **통합 설계 문서.** Windows·Linux 지원, 로컬 Axum과 SQLite, 서버 PostgreSQL, 파일/DB journal과 동기화 계약 및 검증 순서를 정리했다.
- [ ] **공통 데스크톱 이식 및 실기기 검증.** `apps/desktop` 공통 크레이트(OS별 사용자 경로, Windows 안전 파일명·시스템 뷰어·한글 폴백 글꼴·단축키, `scripts/package-windows.ps1`, 백엔드 NTFS reparse point 차단)를 구현·교차 타깃 검증했다. Windows·Linux 실기기 GUI, OS ACL·named pipe IPC 및 한글 IME 입력 검증이 남아 있다.
- [x] **독립형 앱 실행.** `apps/desktop`이 내장 `knowledgeos-backend` 자식 프로세스를 임시 루프백 포트(`127.0.0.1:0`)·임시 CSPRNG 인증·OS 파일 락 single-writer·stdin EOF 정상 종료로 자동 관리하며, `로컬 Vault (독립 실행)` / `서버 연결` 모드를 UI에서 구분한다. 신규 Vault 생성·검색·노트/첨부·재시작·포트 독립 초안 복구·미인증 차단을 자동 통합 테스트로 검증하고 macOS `.app` 및 Windows `.zip` 패키지에 백엔드 바이너리를 포함했다.
- [ ] **Windows·Linux·macOS 패키징.** Windows x86_64, Linux x86_64, macOS arm64에서 실제 GUI·독립형 동작·패키지 설치 및 회귀를 검증한다.
- [x] **로컬 Object 어댑터.** `KnowledgeObjectStorage` trait 및 `SqliteObjectStorage`를 `AppState::initialize`의 기본 로컬 경로에 연결하고, 원격 PostgreSQL 없이 Ink Object 생성·재시작·조회·`base_manifest_hash` CAS 수정(`PUT /api/objects/{object_id}/ink`)·`409` 충돌·권한 격리·`reconcile`을 자동 계약 테스트로 검증했다. [Object 저장 계약](docs/specs/object-storage.md)

## 3. Portable Vault 동기화

- [x] **Identity 및 복구 상태.** `backend/src/domain/sync.rs`와 `backend/src/infrastructure/sync_store/`에 UUIDv7 기반 논리 Vault·기기·문서·첨부·폴더·Object·작업·로그 세대 ID, base revision/hash, SQLite(`sync-state.sqlite`) 영속 로컬 상태(`local_sync_cursor`·`local_entities`·`local_outbox`·`local_journal`·`local_conflicts`)와 중앙 상태(`sync_meta`·`sync_devices`·`sync_entities`·`sync_changes`·`sync_receipts`·tombstone)를 구현했다. 기존 Markdown frontmatter에 강제 ID를 삽입하지 않으며 외부/REST/AI/Object 변경을 자동 조정한다.
- [x] **Snapshot·operation 계약.** `/api/sync/v1/{devices,snapshot,changes,operations,blobs,objects,local/*}` 엔드포인트로 기기 등록·폐기, 라이브 계정 범위·권한 검증, 멱등 receipt, Windows 포터블 경로·대소문자 충돌 차단, 스냅샷·증분 변경·범위 검증 blob/Object 전송을 구현하고 `backend/tests/sync_contract.rs`로 검증했다. (다중 노드 운영용 중앙 PostgreSQL 동기화 어댑터는 5단계 운영 전환 범위에서 확장.)
- [x] **두 데스크톱 오프라인 동기화.** `apps/desktop`에 동기화 클라이언트(`src/sync.rs`), 툴바 상태 배지(`동기화됨`/`전송 대기`/`동기화 충돌`/`인증 만료`), 중앙 서버 연결·충돌 해결(`로컬 유지 후 재전송` / `서버 버전 적용`) 패널을 구현하고, 3-프로세스 실동기화 통합 테스트(중앙 Axum + 2개 독립 실행 데스크톱 `LocalCore`)로 오프라인 동시 편집·충돌 보존·해결·수렴을 검증했다.
- [x] **이동·삭제·첨부와 복원.** `Move`, 다중 파일 링크 갱신 원자 묶음(`MoveWithLinks`, stale 링크 시 전체 롤백), 첨부 바이너리 업로드(`POST /api/sync/v1/blobs` SHA-256 검증)·생성/교체(`ReplaceAttachment`)·원본 바이트 다운로드, `Trash`·stale update tombstone 차단·`Restore`, 기기 권한 철회, `log_generation` 회전(`409 resnapshot_required`)을 `backend/tests/sync_contract.rs`로 검증했다.
- [x] **Object 양방향 변경.** `EntityKind::KnowledgeObject`, `UpsertInkObject`(최초 게시 및 `base_manifest_hash` CAS 수정·`409 sync_conflict`), `GET /api/sync/v1/objects/{object_id}` 범위 격리 조회 및 `reconcile_objects_to_log`를 구현·검증했다. [교차 검증 기준](docs/product/roadmap.md#교차-검증-표)

## 4. Galaxy 및 PWA 오프라인 확장

- [ ] **Galaxy 다중 노트·동기화.** [8절 미해결 항목](#readiness)이 남아 있다. 기존 구현 기록은 다음과 같다. `apps/galaxy`에 다중 Markdown/Ink app-private 저장소(`LocalVaultRepository`, 로컬 한글 검색·영속 outbox·충돌 보존·재시작 복원), 공통 `/api/sync/v1/*` 양방향 동기화 엔진(`PortableVaultSyncEngine`, Release 평문 HTTP 차단·`resnapshot_required` 자동 복구)과 `VaultLibraryPanel` UI를 구현하고 Debug/Release 단위 테스트·Release APK·`lintRelease`로 검증했다.
- [ ] **PWA 오프라인 자료.** [8절 미해결 항목](#readiness)이 남아 있다. 기존 구현 기록은 다음과 같다. `frontend/src/services/offlineSyncStore.ts`(계정·origin·Vault별 격리 IndexedDB, `QuotaExceededError` 시 기존 자료 보존, 로컬 한글 검색, 로그아웃 시 기기 폐기·캐시 정리)와 `syncClient.ts`(공통 `/api/sync/v1/*` 동기화·충돌 보존·`resnapshot_required` 복구), `OfflineSyncPanel.tsx` UI를 구현하고 Vitest·`npm run validate`(14개 파일 55건, PWA 검증)로 확인했다.
- [ ] **교차 기기 검증.** Galaxy·Mac·Windows·웹에서 같은 노트 ID, 확정 revision과 원본 hash를 확인한다.
- [ ] **일상 필기와 PDF 주석.** [8절 미해결 항목](#readiness)이 남아 있다. 기존 구현 기록은 다음과 같다. `InkCanvasController`에 다중 페이지(추가·전환·삭제·실행 취소/재실행·직렬화)와 올가미(`Lasso` 다각형 선택·이동·삭제), `PdfAnnotationStore`(PDF 원본 바이트 변형 없이 SHA-256 보존 + 주석 오버레이 연결)와 `SharePdfExporter`(다중 페이지 벡터 PDF 1.4 스트림 저장), `NoteScreen` SAF `CreateDocument` 저장·취소/오류 처리를 구현하고 Debug/Release 단위 테스트와 Release APK로 검증했다. (실기기 저장 PDF 외부 뷰어 재열람은 `Galaxy 실기기`에서 확인.)
- [ ] **기존 노트 이전과 검색.** `SamsungNotesImporter`(PDF/SDOCX 안전 가져오기, Zip-slip·크기 제한 차단, 복원 범위·미지원 엔트리 리포트), `VaultLibraryPanel` SAF `OpenDocument` UI 연결 및 `InkDocumentV1` 필기 인식 텍스트 한국어 로컬 검색을 구현·재시작 복원 단위 테스트했다. 실제 삼성 노트 샘플 파일과 온디바이스 한국어 필기 OCR 엔진 연동 검증이 남아 있다. [삼성 노트 대체 기준](docs/product/vision.md#삼성-노트-대체-완료-기준)

## 5. 운영 전환 및 AI 후속

- [x] **호스팅 회원가입.** Tailscale 폐쇄망 기준으로 1회용 관리자 초대 링크(`invitations`, 원문 토큰 미저장·도메인 분리 SHA-256만 저장, 역할 `reader`/`editor` 및 `users/<id>` 개인 폴더 자동 생성 바인딩)와 선택적 가입 신청(`KNOWLEDGEOS_ALLOW_SELF_REGISTRATION`, `pending_approval` 승인 전 403 Zero-Access)을 `POST /api/web/register`, `GET /api/web/invites/{token}` 및 React 회원가입 화면에 구현·자동 통합 테스트(`hosted_accounts_contract`, `hostedAdmin.spec.tsx`)로 검증했다. [웹 세션 API](docs/specs/api.md) · [호스팅 계정 설정](deploy/k3s/README.md#호스팅-계정-로그인)
- [x] **호스팅 관리자 페이지.** 최초 운영 관리자 CLI 부트스트랩(`set-web-account --admin`, `deploy/k3s-hosted-accounts/set-web-account.py --admin`), 단일 `knowledgeos` DB `knowledgeos_auth` 스키마 v2(`users`·`invitations`·`web_sessions`·`api_tokens`·`audit_events`, 기존 `knowledgeos_web_accounts` 무손실 이관), `ops_admin` 전용 `/api/admin/{users,invites,audit}` 및 React `AdminPanel`을 구현했다. 일반 계정 관리 API `403` 차단, 계정 비활성화 직후 기존 웹 세션·동기화 기기(`sync_devices`)·Scoped MCP 토큰 즉시 `401` 일괄 폐기, 마지막 관리자 보호 및 불변 감사 이력 기록을 자동 계약 테스트로 검증했다.
- [ ] **호스팅 계정 운영 검증.** 실제 Vault를 연결하기 전에 합성 데이터로 가입 → 권한 부여 → 로그인 → 비활성화 흐름을 HTTPS에서 검증한다. 서버 DB 접속 정보는 기존 Secret 경로를 사용한다. 웹·앱 비밀번호와 MCP 랜덤 토큰은 기존 인증 경로를 각각 사용한다.
- [ ] **Vault 사본 전환 리허설.** Ubuntu에 호스팅한 사본을 Mac에서 HTTPS로 열어 대표 작업 및 원본 복귀를 확인한다. Windows 파일명 호환성·기기 동기화 및 중앙/로컬 백업 복원을 확인한 뒤 운영 전환을 별도 결정한다. [Obsidian 대체 기준](docs/guides/obsidian-migration.md#obsidian-대체-완료-기준)
- [x] **내장 MCP 읽기·쓰기 연동.** Axum 내장 Streamable HTTP(`POST /mcp`, Bearer 인증 + Origin 검증)와 로컬 `stdio`(`knowledgeos-backend mcp-stdio [--role] [--root]`)를 구현하고, 합성 Portable Vault에서 권한 제한 검색·조회·트리·생성·`base_hash` OCC 수정·이동(링크 갱신)·휴지통 복원 및 `stdout` 순수 JSON-RPC 바이너리 E2E(`mcp_contract`)를 검증했다. [내장 MCP 명세](docs/specs/api.md#내장-mcp)
- [x] **Codex·Antigravity 공유 인계 스킬.** 같은 Vault의 프로젝트 폴더에서 인계 노트를 검색·조회·기록한다. 두 계정 간 합성 Vault 계약 검증과 별개로 실클라이언트 연결을 확인한다. [연결 및 인계](docs/guides/development.md#codex와-antigravity의-프로젝트-인계)
- [ ] **Secure Vault 기기 복제.** 로컬 key lifecycle, 키 공유·회수·분실 복구 및 보호된 원본 접근 계약을 확보한 후 확장한다. [Secure RAG](docs/specs/secure-rag.md)

## 6. Archify · Graphify 최신 산출물 기반 취약점 및 슬롭코드 점검 (2026-12-25)

아래는 분리 이전의 과거 산출물이다. 현행 검증은 [8절](#readiness)을 따른다.
- **Archify 최신 산출물** (`2026-12-24 22:57~22:58`): `.archify/architecture-knowledgeos-overview-20261224-225258/` (`candidate.json`, `knowledgeos-architecture.html`, `knowledgeos-architecture.finalize-summary.json`, `review-2/knowledgeos-architecture.browser-check.json`) — 모든 코드 인용(`sources`/`citations`) 파일·라인 정합성은 유효하나 헤드리스 브라우저 검증 게이트(`browser-check`)는 미통과 상태.
- **Graphify 최신 산출물** (`2026-12-24 22:53`): `graphify-out/` (`GRAPH_REPORT.md`, `graph.json`, `graph.html`, `build.py`) — 총 246개 파일, 3,469 노드, 5,808 엣지(EXTRACTED 59% / INFERRED 41%), 139개 커뮤니티, 고립 노드 471개.

### 6.1 코드베이스 보안 취약점 및 하드닝 TODO

- [x] **[High] 백엔드 Rate Limiter의 `X-Forwarded-For` 헤더 스푸핑 우회 차단.** `backend/src/config.rs`(`trust_proxy_headers`, 기본 `false`), `backend/src/api/web_session.rs`(`client_rate_limit_key`: 신뢰 프록시 미설정 시 헤더 무시, 설정 시 `X-Real-IP` 또는 rightmost `X-Forwarded-For` 사용), `backend/src/application/web_access/rate_limit.rs`(계정 ID 단독 실패 버킷 병행) 및 `docker/nginx.conf`·`deploy/k3s/configmap.yaml`(`X-Real-IP $remote_addr`)를 적용하고 단위·계약 테스트(`hosted_accounts_contract`)로 검증했다.
- [x] **[Medium] 회원가입(`POST /api/web/register`) 및 초대 조회(`GET /api/web/invites/{token}`) Rate Limit·동시성 보호 추가.** `docker/nginx.conf`·`deploy/k3s/configmap.yaml`에 두 경로의 `knowledgeos_login` Rate Limit을 추가하고, `backend/src/api/web_session.rs`에 스코프별 실패 버킷(`invite_peek`/`register`)과 Argon2id 동시성 세마포어를 적용해 `hosted_accounts_contract`로 검증했다.
- [x] **[Medium] `PgAuthStore` 최대 활성 PostgreSQL 커넥션 상한(Bounded Pool) 강제.** `backend/src/infrastructure/web_account_pg/mod.rs`에 `BoundedConnectionPool`(기본 최대 활성 16, `KNOWLEDGEOS_ACCOUNTS_PG_MAX_CONNECTIONS` 1..=64, 5초 획득 타임아웃, RAII 슬롯 반환)을 도입하고 `pool_tests`로 검증했다.
- [x] **[Medium] 프론트엔드 Nginx 보안 헤더 및 초대 토큰 URL 노출 제거.** `docker/nginx.conf`와 `deploy/k3s/configmap.yaml`의 `server` 및 모든 `Cache-Control` `location` 블록에 `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`를 적용하고, `frontend/src/react/workspace/WebWorkspace.tsx`에서 `?invite=<token>` 파싱 직후 `window.history.replaceState`로 즉시 제거하도록 수정해 `hostedAdmin.spec.tsx`와 `npm run validate`로 검증했다.
- [x] **[Low-Medium] 초대 가입(`register_with_invite`) 시 DB 커밋과 개인 폴더(`users/<id>`) 생성 원자성 보강 및 PG TLS 호스트명 검증 점검.** `backend/src/api/web_session.rs`·`vault_ops/mod.rs`에서 개인 폴더를 DB 소비 전 선행 생성하고 DB 실패 시 빈 폴더만 안전 롤백하도록 보강해 `hosted_accounts_contract`로 검증했다. `backend/src/infrastructure/pg_tls.rs`는 `rust-postgres` `SslMode::Require` + `native-tls`에서 `danger_accept_invalid_certs(false)`·`danger_accept_invalid_hostnames(false)`(인증서 체인 및 호스트명/SAN 검증)를 명시 강제하도록 확인·고정했다.

### 6.2 코드베이스 슬롭코드 · 죽은 코드 · 구조 부채 정리 TODO

- [x] **[High / Dead Code] `PgAuthStore` 전환 후 방치된 구형 30초 풀스캔 캐시 코드(~175줄) 삭제.** 미사용 `LiveWebAccounts`, `HostedAccountSource`, `load_web_accounts`, `fetch_password_accounts`, `RELOAD_TTL_ENV`, `with_live_web_accounts`를 제거하고 `backend/src/state.rs`가 `config.web_accounts`(`static_web_accounts()`)를 직접 참조하도록 단순화했다.
- [x] **[Medium / God Nodes & 중복] 호스팅 인증 모듈 분할 및 테스트 더블(`InMemoryHostedAuthStore`) 분리.** `web_account_pg.rs`를 `backend/src/infrastructure/web_account_pg/{mod,mapping,auth,admin}.rs`로 분할하고, 검증·권한 교집합·마지막 관리자 보호·상태 전이 규칙을 `backend/src/application/web_access/hosted.rs` 공통 도메인 헬퍼로 통합했다. `InMemoryHostedAuthStore`는 `backend/tests/support/hosted_auth_memory.rs`로 분리해 프로덕션 크레이트에서 완전히 제거하고 `cargo clippy --all-targets -- -D warnings`와 전체 테스트로 검증했다.
- [x] **[Low-Medium / AI 주석 슬롭] 기초 문법 해설형 AI 교과서 주석 정리.** `backend/src/{config,main,state,lib}.rs`, `backend/src/api/error.rs`, `backend/src/infrastructure/markdown_writer.rs`의 문법 해설형 주석을 보안·도메인 불변 조건 중심의 간결한 주석으로 정리했다.
- [x] **[Low / 이식성 슬롭] 운영 스크립트의 사용자 홈 절대 경로 하드코딩 제거.** `deploy/k3s/manage-npm-route.py`의 `KUBECTL` 하드코딩을 `os.environ.get("KUBECTL") or shutil.which("kubectl") or "kubectl"`로 교체하고 문법 검증했다.

### 6.3 Archify · Graphify 산출물 자체 취약점 및 저장소 위생 TODO

- [x] **[High / Artifact XSS] `graphify-out/graph.html` 저장형 DOM XSS 및 제네릭 식별자 깨짐 수정.** 별도 산출물 저장소(`KnowledgeOS-Artifacts`)로 이관하면서 `graphify/build.py` 및 `scripts/sync-from-knowledgeos.sh`에 `showInfo()`/`LEGEND` 무이스케이프 `innerHTML`·인라인 `onclick`을 `textContent` 기반 DOM API로 자동 치환하는 보안 후처리를 적용했다.
- [x] **[Medium / Supply Chain] `graphify/latest/graph.html` 미고정 외부 CDN(`unpkg.com`) 제거 또는 버전 고정 + SRI·CSP 적용.** `KnowledgeOS-Artifacts/graphify/vendor/vis-network.min.js`(v9.1.9, SHA-256 고정 검증)와 MIT 라이선스를 로컬 벤더링하고 `graphify/build.py`·`latest/graph.html`에 오프라인 인라인 번들과 엄격 `Content-Security-Policy`(`default-src 'none'; ...; connect-src 'none'`)를 적용해 오프라인 JSDOM에서 `vis.Network`/`vis.DataSet` 정상 로드 및 외부 CDN 참조 0건을 검증했다.
- [x] **Archify 기본 브라우저 검사.** 2026-12-26 Mac Chrome에서 통과했다. 출처 검증 옵션은 배포 메타데이터 누락으로 실패했다. 후속 작업은 KnowledgeOS-Artifacts의 `TODO.md`에 기록했다.
- [x] **[Low / 저장소 위생 & 그래프 노이즈] 메인 저장소에서 `.archify/`·`graphify-out/` 제거, `.gitignore` 차단 및 산출물 저장소 분리(`KnowledgeOS-Artifacts`).** 메인 저장소에 추적되어 있던 `.archify/`·`graphify-out/`(약 16.5만 줄)을 제거 및 `.gitignore`로 차단하고, 최신 확정 산출물(절대 경로가 포함된 receipt·`review-*`·`cache/` 제외)을 `https://github.com/PinkPG89/KnowledgeOS-Artifacts.git`으로 완전 이관했다. `graphify/build.py`도 기본 프로덕션 코드 전용 추출(`--include-tests` 선택)로 분리했다.

<a id="shared-memory-handoff"></a>
## 7. 공유 기억과 멀티플랫폼 지원 인계

**기준** 2026-12-25, `main` · `f95767f`. [아키텍처 감사 보고서](docs/architecture/shared-memory-audit-2026-12-25.md)의 8절에 재실행 명령, 9절에 완료 기준이 있다. 시작할 때 `git status --short`와 `git log -1 --oneline`으로 현재 상태를 대조하고 기존 미커밋 변경을 보존한다.

**유지할 원칙** 사용자와 에이전트는 같은 권한 범위의 지식을 공유한다. 단일 Rust/Axum 코어, Portable Markdown·Object 원본, Local-first, REST·MCP와 기존 클라이언트를 유지한다. AI 없이도 노트를 작성·검색·편집할 수 있어야 한다. Codex와 Antigravity는 독립 하네스를 유지하고 Herdr는 터미널과 원격 접근을 맡는다. KnowledgeOS에 작업 배정이나 세션 실행 기능을 추가하지 않는다.

**검증 기준선** 백엔드 328건 통과 집계 중 PostgreSQL 실연동 1건은 설정 부재로 건너뛰었다. 합성 계정 간 MCP 인계와 Linux의 중앙 서버·두 LocalCore 통합 테스트가 통과했다. 실제 하네스 간 이관과 플랫폼별 실기기 검증은 별도다.

### 7.1 공유 기억 후속 작업

- [x] **P0 · 첫 작업** 합성 Vault에서 최초 연결 시 동일 경로의 서로 다른 본문 덮어쓰기 및 2차 로컬 편집 후 `resnapshot_required`(`reset-cursor` → `apply-snapshot`) 데이터 유실 2건을 `backend/src/infrastructure/sync_store/{client.rs,client_db.rs,client_disk.rs}`, `backend/src/api/sync_local.rs`, `apps/desktop/src/sync.rs`에서 수정했다. `apply_snapshot_to_local`의 디스크·outbox 대조 및 `local_conflicts` 영속 보존, 미전송 outbox의 2차 편집 갱신·1차 사본(`base_content`) 보존, 재시작 후 명시적 충돌 해결(`keep_local`/`accept_server`)과 수렴을 `p0_sync_and_memory_regression.rs`, `apps/desktop` 3-프로세스 테스트(`standalone_desktop_preserves_preexisting_local_note_on_first_connect_and_converges_after_restart`) 및 실바이너리 HTTP 재현(`snaptest.py`)으로 검증했다.
- [x] **P0 · 장애 복구** 선행 journal 2단계 커밋(`local_journal.path` 추가, 디스크 교체 전 `pending` 선행 커밋 → atomic rename → `completed` 커밋), 기동 시 크래시 3분기 자동 복구(`recover_incomplete_local_journals`: 교체 전 롤백 / 교체 후 커밋 전 적용 / 외부 수정 격리), 및 전체 복구 세트(원본 Markdown·PNG 첨부·Knowledge Object `object-catalog.sqlite`/blobs/objects·계정 권한·실제 `sync-state.sqlite` 기기/cursor/`log_generation`, 파생 검색 색인 제외)의 격리 환경 핫 백업(`VACUUM INTO`)·복원 드릴(원본 hash·Object manifest·권한 격리·파생 색인 자동 재생성·기존 기기 재접속 증분 동기화)을 `p0_sync_and_memory_regression.rs`로 검증했다.
- [x] **P0 · 신뢰 경계** `backend/src/application/memory_governance.rs`를 추가해 MCP `search`·`fetch`와 `/api/ai/drafts`에 동일한 규칙 기반 credential 탐지·마스킹(`[REDACTED:credential]`), 비신뢰 자료 프레이밍(`content_trust.untrusted_data = true`, `content_trust_notice`), frontmatter 자기 승인 무시(`approval_status = "unverified"`, `self_claimed_approval_ignored`) 정책을 연결하고 `p0_sync_and_memory_regression.rs`와 단위 테스트로 검증했다. (서버 측 별도 승인 레지스트리 상태 전이는 P1 기억 분류·이력 범위.)
- [ ] **P1 · 기억 분류와 이력** 기존 노트를 유지하며 Semantic·Episodic·Procedural·Decision·Working·Handoff를 선택적 메타데이터로 구분한다. 인증된 작성자, 출처, 전후 hash, 승인·만료·대체·철회 상태를 추적한다.
- [ ] **P1 · 검색** 감사 보고서 5~6절의 두 결함을 수정·회귀 검증했다: ① `search_index.rs`에 범위 밖 문서 변화가 점수에 0 영향을 주는 범위 내(scope-local) BM25(제목 5.0·태그 2.0·본문 1.0)를 도입해 `--root` 제한 계정의 점수 0 및 정렬 깨짐을 해결했고, ② `index_sync.rs`(`reconcile_scope_if_drifted`)와 공통 `AppState::search_scoped_fresh`(REST·MCP·AI 초안 공유)로 외부 직접 수정 직후에도 오래된 발췌가 남지 않음을 `p0_sync_and_memory_regression.rs`와 `probe.py`로 검증했다. 기억 유효성·만료 필터, 중복 제거와 응답 예산 정책이 남아 있다.
- [ ] **P1 · 실제 이관** 5절의 [공유 인계 절차](docs/guides/development.md#codex와-antigravity의-프로젝트-인계)로 별도 계정에서 작성·인수·갱신·오래된 hash 거부·새 세션 재열람을 확인한다.
- [ ] **P2 · 규모 검증** 문서 수와 동시 접속을 늘려 지연, CPU·RSS, 색인 지연, 응답량과 실제 입력 토큰을 측정한다.

### 7.2 클라이언트 호환성 확인

- [ ] **macOS·Windows·Linux** 1~2절의 공통 데스크톱 회귀 항목을 OS별로 검증한다. 오프라인 한글 작성·검색·재시작·재연결·충돌 해결 결과를 각각 기록한다.
- [ ] **Android/Galaxy** 4절의 모바일 동기화와 함께 S펜·Ink 원본, 오프라인 저장, 강제 종료 후 복원과 재동기화를 실기기에서 확인한다.
- [ ] **Web PWA·iOS/iPadOS** 기존 PWA로 iPhone·iPad Safari와 홈 화면 실행을 각각 시험한다. 로그인, 선택 자료 오프라인 보관·편집, 재연결, 계정 전환 시 격리를 검증한다. iOS 네이티브 앱은 현재 미구현이며 신규 개발 여부는 별도 결정한다.

각 작업 후 [인계 기록 규칙](docs/guides/development.md#작업-인계-기록-규칙)에 따라 변경 파일·명령·검증 환경·결과·미확인 항목을 남기고 검증된 항목만 체크한다.

<a id="readiness"></a>
## 8. 2026-12-26 실사용 재점검

`main`의 `8cfb8ca`와 KnowledgeOS-Artifacts `470eba0` 기준이다. **Mac 독립형 Markdown은 사본으로 시범 사용 가능하다. 원본 전환·다기기 주 저장소 사용은 아래 P0 해결과 5절 복원 리허설까지 보류를 권한다.** 1~7절 체크는 당시 검증 범위에 한정한다.

### P0 · 데이터 보존과 동기화

- [x] **Obsidian 재이전 시 대상 편집 보존 · 수정·검증 완료 (2026-12-27).** `scripts/migrate-obsidian-vault.sh`가 `--dry-run` 시 실제 대상(`$ACTIVE_IMPORT`·`$TRASH_IMPORT`)과 SHA-256 대조해 충돌을 보고하고, `--execute` 기본 재실행은 대상 변경 감지 시 덮어쓰지 않고 종료 코드 3으로 중단하며, `--execute --preserve-target`는 대상 편집본을 보존하고 상이한 원본 사본만 `import-conflicts/<timestamp>/{active,trash}/`(`chmod go-rwx`)에 격리 저장한다. 합성 한글 Vault 활성 노트·휴지통 양쪽 해시 대조 및 `docs/guides/obsidian-migration.md` 재실행 안내 갱신까지 검증했다.
- [x] **최초 연결·재스냅샷 누락 · Desktop·PWA·Galaxy 수정·검증 완료 (2026-12-27).** Desktop(10절)에 이어 PWA(`frontend/src/services/{syncHttpClient,syncClient,offlineSyncStore}.ts`)와 Galaxy(`apps/galaxy/.../{PortableVaultSyncEngine,LocalVaultRepository}.kt`)도 `next_after_entity_id` 전체 페이지 소비, 첫 페이지 `snapshot_cursor` 고정 및 최종 페이지 커서 지연 확정(중단 시 `logGeneration` 미확정으로 멱등 재개), 재스냅샷 삭제 캐시 정리(clean 삭제)·격리(dirty/outbox 충돌 보존)를 구현하고 다중 페이지·중단 재개·재스냅샷 회귀 테스트로 검증했다.
- [x] **다른 기기 변경 건너뛰기 · PWA·Galaxy 수정·검증 완료 (2026-12-27).** PWA(`syncClient.ts`)와 Galaxy(`PortableVaultSyncEngine.kt`) 모두 전송 영수증 `change_seq`로 `lastSeq`를 앞당기지 않고 수신 적용 완료 커서만 저장하며 `has_more` 전체 페이지를 소비하고 push 후 `/changes` 추격을 수행하도록 수정했다. `change_seq=3` 영수증 직후 다른 기기의 `seq=2`·`seq=4`(`has_more=true`) 누락 없이 수렴하는 회귀 테스트를 PWA·Galaxy 양쪽에서 검증했다.
- [x] **PWA 본문·전송 대기열 원자성 · 수정·자동 검증 완료 (2026-12-27).** `frontend/src/services/{offlineSyncStore,syncClient}.ts`에서 `saveDocumentAndOutboxAtomic`(단일 IndexedDB readwrite 트랜잭션 및 메모리 저장소 사전 용량 검사 롤백)과 `applyPushReceiptAtomic`(`operationId`별 영수증 제거, 전송 중 후속 편집의 `localDirty=true` 보존 및 `baseRevision`/`baseHash` 갱신)을 구현하고 `offlineSync.spec.tsx`에서 `QuotaExceededError`(한도 5바이트) 원자 롤백 및 후속 편집 재전송을 검증했다. (실제 브라우저 강제 탭 종료 수동 확인은 별도 실기기 검증 범위.)
- [x] **Galaxy Ink 충돌 처리 · 수정·검증 완료 (2026-12-27).** `LocalVaultRepository.kt`·`VaultPersistenceCodec.kt`·`PortableVaultSyncEngine.kt`에서 원격 Ink 수신(`applyRemoteInk`) 및 push 409 시 미전송 로컬 `.kosink.json`을 덮어쓰지 않고 `VaultNoteKind.INK` 충돌(`serverTitle` 포함)로 양쪽 Ink 사본을 보존하며, `keepLocal`/`acceptServer` 해결 시 검증된 Ink JSON(`.kosink.json`·`upsert_ink_object`)으로 처리하도록 수정했다. 재시작·재전송 후 `VaultNoteKind.INK`, 획 수, manifest hash 일치와 `.md` 미생성을 `LocalVaultRepositoryTest`·`PortableVaultSyncEngineTest`(Debug/Release)로 검증했다.

### P1 · 사용자가 실제로 수행할 수 있는 기능

- [x] **Galaxy 올가미 연결 · 구현 및 단위 테스트 완료 (2026-12-29).** `InkCanvasController.kt`(`LassoGestureSession`, `selectedBoundsUm`, `selectionContainsPoint`)와 `InkAuthoringHost.kt`에서 `ActiveEditorTool.Lasso` 입력을 `InProgressStrokesView`에서 분리해 다각형 점선 선택·선택 영역 박스 표시·드래그 이동(단일 Undo 커밋)·삭제/실행 취소를 연결하고 선택선이 필기 획으로 남지 않음을 `MultiPageAndLassoTest`로 검증했다. (Galaxy 실기기 S펜 터치 체감 검증은 `Galaxy 실기기` 항목에서 별도 확인.)
- [x] **PDF 원본과 주석 함께 열기 · 구현 및 단위 테스트 완료 (2026-12-29).** `PdfAnnotationAndExport.kt`에 실제 `/Type /Page`·`/MediaBox`/`/CropBox`·`/Rotate` 파서(`inspectPdfPages`), 32 MiB 스트림 크기 상한(`readBoundedStream`, `NoteScreen.kt` 적용), 회전·혼합 크기 다중 페이지 좌표 사상 및 원본 스트림+주석 합성 내보내기(`SharePdfExporter.exportAnnotatedPdf`), `InkAuthoringHost.kt`의 Android `PdfRenderer` 원본 페이지 배경 렌더링을 연결하고 회전(90°/270°)·혼합 크기 다중 페이지 PDF 원본 SHA-256 불변성·재시작 복원·크기 제한 차단을 `PdfExportAndSamsungImportTest`로 검증했다. (실기기 외부 뷰어 출력 재열람은 `Galaxy 실기기`에서 별도 확인.)

### P2 · 중복·오래된 설명과 검증 공백

- [x] README의 단일 페이지·양방향 동기화·오프라인 미구현 설명을 현재 구현과 실기기·승인 제약에 맞게 갱신했다.
- [x] `.github/workflows/web-and-galaxy-ci.yml`을 추가해 frontend·Galaxy 변경 시 각각 검증이 실행되게 구성했고, `hosted_accounts_contract.rs:635` PostgreSQL 실연동 테스트를 `#[ignore]`로 분리해 미설정 시 성공 집계되지 않게 바로잡았다.

### 이번 검증 범위

- [x] Mac mini macOS arm64에서 백엔드 빌드 후 `cargo test --locked --manifest-path backend/Cargo.toml --no-fail-fast` 결과 340건 성공 집계. 이 중 PostgreSQL 계정 테스트 1건은 환경변수 부재로 본문을 실행하지 않았다. Desktop `--include-ignored` 23건 통과(실제 Axum 자식 프로세스·재시작·동기화 포함).
- [x] frontend `npm run validate` 통과(57건, 린트·타입·빌드·PWA 산출물). Galaxy Gradle 오프라인 Debug/Release 단위 테스트 각 18건 결과 확인 및 Debug APK 빌드 성공(기존 캐시 사용).
- [ ] Ubuntu 운영 배포·실제 PostgreSQL, 상단의 Mac 확인 범위 외 OS별 GUI와 설치 패키지, Galaxy S펜·iOS Safari, 실제 Vault 및 계정 간 MCP 이관은 이번에 검증하지 않았다. 5절과 7절 절차로 별도 확인한다.

<a id="markdown-ui-and-gap-todo"></a>
## 9. Markdown 편집 툴바 · 렌더링 · 키워드 하이라이팅 및 클라이언트 미구현 기능 TODO (2026-12-27)

기준 커밋 `b1c6118`. 백엔드 API·제품 명세([제품 설계](docs/product/vision.md), [Obsidian 대체 기준](docs/guides/obsidian-migration.md#obsidian-대체-완료-기준), [API 명세](docs/specs/api.md)) 대비 데스크톱(`apps/desktop`)과 웹(`frontend`)에서 빠졌거나 원문으로 노출되던 기능들을 전수 점검하여 편집·열람·보조 패널과 웹/데스크톱 기능 격차를 디자인 기준([데스크톱 UI 기준](apps/desktop/DESIGN.md))에 맞춰 배치·구현하고 남은 후속 항목을 정리했다.

### 9.1 이번 단계에서 구현 · 검증 완료한 항목

- [x] **데스크톱 Markdown 서식 툴바 및 단축키 (`apps/desktop/src/app/markdown_toolbar.rs`, `ui_document.rs`).** 편집·분할 카드 상단에 제목(`H1`–`H3`), 강조(`굵게` `⌘/Ctrl+B`, `기울임` `⌘/Ctrl+I`, `취소선`, `형광펜 ==`, `인라인 코드`), 목록(`글머리`, `번호`, `할 일 - [ ]`, `인용 >`, `콜아웃 [!NOTE]`), 지식 연결·구조(`[[노트]]`, `외부 링크` `⌘/Ctrl+K`, `![[첨부]]`, `코드 블록`, `2열 표`, `구분선`) 및 우측 `찾기`(`⌘/Ctrl+H`) 툴바를 일체형으로 배치했다. 문자(char) 인덱스 기반으로 다중 바이트 한글 선택 영역을 안전하게 토글하며, 창 폭(1160pt / 700×520pt / 분할 폭)에 따라 `삽입 ▾`·`더보기 ▾`·`서식 ▾` 오버플로 메뉴로 자동 수납되어 버튼 잘림이 없음을 실화면 캡처로 확인했다.
- [x] **데스크톱 Markdown 원문 노출 버그 수정 (`apps/desktop/src/app/markdown_view.rs`).** `# 제목`과 코드 펜스 외의 문법이 원문 텍스트 그대로 출력되던 버그를 해결했다. 인라인 서식(`**굵게**`, `*기울임*`, `***굵은 기울임***`, `~~취소선~~`, `` `코드` ``, `==하이라이트==`), 다단계 글머리·번호 목록, 클릭 토글 가능한 할 일 체크리스트(`- [ ]` ↔ `- [x]`), 인용문 및 시맨틱 콜아웃(`[!NOTE]`·`[!TIP]`·`[!IMPORTANT]`·`[!WARNING]`·`[!CAUTION]`), GFM 정렬 표, 언어 배지·복사 버튼이 포함된 코드 블록 카드, 외부 하이퍼링크, 저장 전 실시간 `[[위키링크]]`·상대 링크 칩, 클릭 시 검색으로 이어지는 `#태그` 칩과 접이식 YAML 문서 속성 카드를 렌더링한다.
- [x] **편집기 및 코드 블록 키워드별 색상 하이라이팅 (`apps/desktop/src/app/syntax_highlight.rs`, `frontend/src/react/document/useCodeMirrorEditor.ts`).**
  - 데스크톱: `TextEdit::multiline` 전용 바이트 무손실(`job.text == source`) `LayoutJob` 하이라이터로 YAML 속성 키/값, 헤딩, 강조/형광펜, 위키링크/URL, `#태그`, 콜아웃·상태 키워드(`TODO`, `FIXME`, `NOTE`, `WARNING`, `DONE`) 및 코드 블록 다중 언어(Rust·Python·TS/JS·SQL·Shell·Kotlin·YAML/JSON) 예약어·타입·문자열·숫자·매크로·주석 색상을 구분한다.
  - 웹 PWA: CodeMirror `HighlightStyle` + `codeLanguages`(JS/TS/JSX/TSX/HTML/CSS) + 확장 토큰 `MatchDecorator` 플러그인(`[[위키링크]]`, `![[첨부]]`, `==강조==`, `#태그`, `[!CALLOUT]`, 상태·코드 키워드) 및 미리보기 코드 블록 토큰 하이라이팅(`.tok-keyword` 등)을 적용했다.
- [x] **실시간 분할 보기(`열람` · `편집` · `분할`, `⌘/Ctrl+E`) 및 데스크톱 미연결 기능 배치 (`ui_document.rs`, `ui_inspector.rs`, `ui_list.rs`, `ui.rs`, `api.rs`, `workspace.rs`).**
  - `DocumentMetadata`의 `headings`·`tags`를 본문 상단 태그 바, 할 일 진행률(`☑ 완료/전체`), 우측 접이식 `목차 · 연결` 패널(섹션 점프·백링크)로 연결했다.
  - 백엔드에 구현되어 있던 **AI 근거 초안 생성·채택(`POST /api/ai/drafts`, `POST /api/ai/drafts/accept`)** 과 **S펜 필기 Knowledge Object 열람(`GET /api/objects`, `GET /api/objects/{id}` 벡터 스트로크 캔버스)** 을 우측 접이식 보조 패널(`AI 초안` / `필기 객체`, 960pt 미만 `도구 ▾` 수납 및 760pt 미만 상단 컴팩트 전환)로 배치했다.
  - 노트 `사본 만들기…`, 하위 폴더 `현재 폴더 이동·이름 변경…`(`POST /api/move`), 검색어 즉시 초기화(`×`), 하단 줄·단어·글자 수 상태 바를 추가했다.
- [x] **문서 본문 내 찾기/바꾸기(`⌘/Ctrl+H`) 및 `[[` 위키링크 자동완성 바 (`apps/desktop/src/app/editor_assist.rs`, `useCodeMirrorEditor.ts`).** 데스크톱 편집기에 대소문자 무시 유니코드 본문 찾기·이전/다음 이동·단건/전체 바꾸기 바와 `[[` 입력 시 현재 문서 `#섹션`·폴더 노트·연결 문서 후보를 즉시 완성하는 위키링크 자동완성 바를 추가했고, 웹 편집기 툴바에도 CodeMirror 본문 찾기·바꾸기(`찾기`) 토글을 연결했다.
- [x] **웹 PWA 메타데이터·목차·동명 후보 선택·첨부 미리보기·백링크 연결 (`frontend/src/services/vaultOpsClient.ts`, `DocumentPane.tsx`, `markdownRenderer.ts`).** 웹 `DocumentPane`에 `GET /api/metadata/{*path}`와 `GET /api/attachments/{*path}`를 연결해 접이식 YAML 속성 카드, 접이식 문서 목차(Outline), 태그·할 일 진행률, 동명 노트/첨부 후보 선택 배너(`status === 'ambiguous'`), 이미지·PDF 인라인 첨부 미리보기 및 하단 연결·백링크 패널을 배치했다.
- [x] **웹 PWA Vault 정리 UI (`frontend/src/react/navigation/FileTreePanel.tsx`, `useNavigationTree.ts`).** 웹 파일 트리 상단에 `＋폴더`(`POST /api/directories`), 선택 파일·폴더 `이동`·이름 변경(`POST /api/move`, 링크 자동 갱신 건수 안내), `휴지통` 이동·목록·복원(`DELETE /api/files/{*path}`, `GET /api/trash`, `POST /api/trash/restore`) UI를 배치하고 자동 테스트로 검증했다.

### 9.2 점검에서 확인된 후속 미구현 기능 TODO (외부 디코더·신규 서버 API·고급 뷰어)

- [ ] **[데스크톱 · 첨부 이미지 포맷] JPG·GIF·WEBP 인라인 이미지 디코딩 확장.** 백엔드 `GET /api/attachments/{*path}`는 `.png` 외에 `.jpg`·`.jpeg`·`.gif`·`.webp`도 반환하지만 `apps/desktop/Cargo.toml`의 `image` 크레이트가 현재 `features = ["png"]`만 활성화되어 비-PNG 이미지는 시스템 뷰어 열기로 안내된다. `Cargo.lock` 갱신 및 `cargo audit` 검증과 함께 `jpeg`·`gif`·`webp` 디코더를 활성화하고 `attachment_viewer.rs`의 인라인 미리보기를 확장한다.
- [ ] **[백엔드 · 클라이언트 공통] 일반 REST 첨부파일 직접 업로드 엔드포인트 및 로컬 파일 가져오기 UI.** 동기화 API(`POST /api/sync/v1/blobs`)와 별개로 데스크톱·웹 편집기에서 외부 이미지·PDF를 드래그 앤 드롭하거나 파일 선택기(`rfd` / `<input type="file">`)로 `_attachments/`에 바로 업로드(`POST /api/attachments`)하고 `![[파일명]]`을 자동 삽입하는 흐름을 추가한다.
- [ ] **[데스크톱 · 호스팅 운영] 데스크톱 로그인 화면의 호스팅 초대 수락·회원가입 및 Scoped MCP 토큰(`kos_pat_...`) 발급 UI.** 현재 웹(`WebWorkspace.tsx`, `AdminPanel.tsx`)에만 구현된 초대 가입과 개인 MCP 토큰 관리 기능을 데스크톱 `서버 연결` 모드에도 선택적으로 제공한다.
- [ ] **[비주얼 그래프 & Obsidian 고급 포맷] 노트 연결 그래프 뷰 및 Mermaid / 수식(KaTeX) / `.canvas` · `.base` 읽기 전용 뷰어.** [Obsidian 전환 가이드](docs/guides/obsidian-migration.md#obsidian-대체-완료-기준)의 전환 검토 항목에 맞춰 메타데이터 링크 기반 로컬 그래프 뷰와 코드 블록 `mermaid` 다이어그램 렌더링을 단계적으로 추가한다.

## 10. 백엔드 운영 차단 결함 수정과 보안·코드 정리 (2026-12-27)

기준 커밋 `69173b5` (`msg_8a87937e84dc` 이관 작업). 실측 결함별 실패 회귀 테스트를 먼저 작성해 재현한 뒤 수정·검증했다.

### 10.1 구현 · 검증 완료

- [x] **P0 · 동기화 원본 유실(원격 이동·삭제 및 CP949 비-UTF-8 원본 보존).** `backend/src/infrastructure/sync_store/{client_disk.rs,client_db.rs,client.rs}`에서 ① `LocalDiskFile`(`Missing`/`Utf8`/`Unreadable`) 도입으로 읽기 실패·비-UTF-8(CP949) 파일과 미존재를 분리해 최초 스냅샷·원격 이벤트·`scan-outbox`가 원본 바이트를 덮어쓰거나 삭제(`Trash`)하지 않고 충돌로 격리하도록 수정, ② 원격 이동·삭제 시 기존 경로 최종 상태를 재검사해 `scan-outbox` 직후 추가 편집 원본과 DB 충돌 본문을 보존, ③ 정상 원격 이동을 **새 파일 atomic 게시 → 기존 경로 해시 재검증 후 제거** 순서로 바로잡고 `remote_delete` 2PC journal 복구 3분기(적용/롤백/격리)를 구현·검증했다(`p0_sync_and_memory_regression`, `move.py move/delete`, `legacy.py`, `resolved.py`).
- [x] **P0 · MCP 비가역 마스킹 교체 차단 및 민감 문서 메타데이터·AI 초안 일관 보호.** `backend/src/application/memory_governance.rs`, `backend/src/mcp/tools.rs`, `backend/src/api/ai_drafts.rs`에서 ① `tool_update_note`가 민감(마스킹 대상) 문서 전체 교체(`redacted_document_write_blocked`) 및 `[REDACTED:credential]` 마커 영속화(`redacted_content_rejected`)를 서버에서 차단(일반 사람용 REST `PUT /api/files/{*path}` 원본 편집은 보존), ② 민감 문서의 `search` `title`, `fetch` `metadata`(`title`·`tags`·`headings`·`links`·`backlinks`, 하이픈 뒤 토큰 앵커 포함) 및 `/api/ai/drafts` 인용 제목·초안에 일관된 보호를 적용·검증했다(`p0_sync_and_memory_regression`, `mcp_contract`, `masked.py`, `meta.py`).
- [x] **P0 · Desktop 다중 페이지 스냅샷·커서 지연 확정·32MiB 청크 분할·증분 `has_more` 추격.** `backend/src/api/sync_local.rs`(`ApplySnapshotBody.commit_cursor`, 기본 `true`로 기존 API 하위 호환), `backend/src/infrastructure/sync_store/client.rs`(`apply_snapshot_page_to_local`), `apps/desktop/src/sync.rs`에서 `next_after_entity_id` 전체 페이지 소비, 첫 페이지 `snapshot_cursor` 고정 후 마지막 청크에서만 커서 확정(중단·재시작 시 미확정 커서에서 멱등 재개), 16MiB 안전 청크 분할(32MiB 한도 준수), `changes` `has_more` 루프 및 스냅샷 직후 `/changes` 추격으로 다른 기기 변경 보존을 구현·검증했다(`p0_sync_and_memory_regression`, `apps/desktop` 106건+ 다중 페이지/증분/청크 통합 테스트, `pages.py`).
- [x] **P1 · `mtime` 유지 편집 색인 정합성 및 정책 실패 fail-closed.** `backend/src/infrastructure/index_sync.rs`의 `reconcile_scope_if_drifted`가 파일 크기·`mtime` 유지 덮어쓰기도 콘텐츠 해시 대조로 즉시 갱신하고 읽기 불가 전환 파일은 색인에서 제거하도록 수정했다. `govern_search_hit(None, ...)` fail-closed로 정책 판단 실패 시 이전 민감 발췌·제목 노출을 차단했다(`p0_sync_and_memory_regression`, `mtime.py`).
- [x] **P1 · 공개 `/api/health` 내부 경로 제거 및 `/api/ready` 의존성 readiness 분리.** `backend/src/api/health.rs`에서 `/api/health`의 `knowledge_root`를 제거하고, `/api/ready`에서 필수 의존성(`vault`, 활성 `hosted_auth` → 실패 시 `503 not_ready`)과 선택 의존성(`search_index`, `sync_store`, `object_storage` → 저하 시 `200 degraded`)을 분리했다. `deploy/k3s/backend.yaml`, `docker/backend.Dockerfile`, `docker/smoke.sh`, `docs/specs/api.md`, `backend/tests/health_contract.rs`를 로컬에서 갱신·검증했다.
- [x] **슬롭 정리 및 OSV 3건 구분.** `api/health.rs`, `api/mod.rs`, `api/files.rs`, `error.rs`, `domain/document.rs`, `tests/health_contract.rs`의 문법 해설형 주석을 정리하고 `is_valid_sha256_hash` 3곳 중복(`api/files.rs`, `mcp/tools.rs`, `domain/sync.rs`)을 `domain::document::is_valid_sha256_hash`로 단일화했다. OSV 3건(`RUSTSEC-2026-0370` `zvariant 4.2.0`, `RUSTSEC-2026-0371` `zbus_names 3.0.0`, `RUSTSEC-2026-0372` `zvariant_derive 4.2.0`)은 `cargo tree --manifest-path backend/Cargo.toml --target all -i zvariant` 기준 기본 Linux·전체 타깃 백엔드 빌드 트리에 포함되지 않는 lockfile 잔재 및 유지보수 중단 공지로 구분 확인했다(`apps/desktop`은 `zvariant 5.15.1`·`zbus_names 4.3.5` 사용).

### 10.2 검증 결과 및 남은 항목

- **검증 환경·결과 (Linux x86_64, 임시 `postgres:18.7-alpine` 포함)**:
  - `cargo fmt --check` 및 `cargo clippy --locked --all-targets -- -D warnings` (backend·desktop 모두 0 경고 통과)
  - 백엔드 전체 테스트 25개 스위트 **348건 통과** (`KNOWLEDGEOS_TEST_ACCOUNTS_POSTGRES_URL` 임시 PostgreSQL 18.7 실연동 `postgres_auth_store_v2_schema_migration_and_lifecycle_when_configured` 포함)
  - 데스크톱 전체 테스트 `--include-ignored` **30건 통과** (실제 Axum 자식 프로세스·다중 페이지 106건+ 스냅샷·105건+ 증분·청크 분할·재시작·충돌 해결 포함)
  - 실바이너리 합성 HTTP 스크립트 8종(`move.py move/delete`, `legacy.py`, `masked.py`, `meta.py`, `mtime.py`, `resolved.py`, `pages.py`) 및 `deploy/k3s/backend.yaml` YAML 파싱 검증 통과
- **후속 추가 완료 (2026-12-27, 8절 잔여 P0 전량 및 백엔드 복잡도 리팩터링)**:
  - `backend/src/infrastructure/sync_store/{client.rs,client_disk.rs}` 고복잡도 4개 함수 분리 리팩터링 완료 (Archify Backend 코드 진단 경고 6건 → 2건, `sync_store` 경고 4건 해소)
  - 8절 잔여 P0 5건(Obsidian 재이전 대상 보존, PWA·Galaxy 다중 페이지 스냅샷/재스냅샷 삭제 정리·격리, 커서 건너뛰기 방지·`has_more`, PWA 원자 저장/작업 ID별 영수증, Galaxy Ink 충돌 보존·유형별 해결) 수정 및 전체 회귀 검증 통과:
    - Backend 25개 스위트 **348건 통과** (임시 `postgres:18.7-alpine` 실연동 `hosted_accounts_contract` 4/4 포함), `fmt`·`clippy -D warnings` 0 경고
    - Desktop `--include-ignored` **30건 통과**, `fmt`·`clippy -D warnings` 0 경고
    - Frontend `npm run validate` 통과 (`oxlint`/`eslint`/`prettier`/`tsc`/Vitest **15개 파일 63건**/PWA 빌드)
    - Galaxy `knowledgeos-android-builder:local` 컨테이너 `verifyInkFixture` 통과 및 Debug/Release 단위 테스트 **각 22건 통과**
    - Obsidian 이관 스크립트 `bash -n` 및 합성 한글 활성·휴지통 해시 대조 회귀 시나리오 통과
- **남은 항목 (별도 승인·후속 작업 범위)**:
  - 8절 P1(Galaxy 올가미 연결, PDF 원본 배경+주석 합성) 및 9.2절 후속 기능
  - 실기기/실브라우저 수동 검증(Galaxy S펜, iOS Safari, 브라우저 탭 강제 종료 용량 초과)
  - 실제 운영 배포 서버(`/api/ready`·`/api/web/auth-config` 404 상태의 구 배포) 갱신, 실제 k3s 매니페스트 적용, 실제 Vault·DB·권한·인증/네트워크 설정 변경(별도 승인 필요)

### 10.3 운영 전 P0 후속 수정 · 원격 삭제 실패 처리와 Vault 쓰기 장애 감지 (2026-12-28)

기준 커밋 `13e0ca5` (`msg_4188da193d12` 인계 작업, 기존 Desktop·가이드·패키징 미커밋 변경 7건 보존). 실패 회귀 테스트를 먼저 작성·재현한 뒤 수정·검증했다.

- [x] **P0 · 원격 삭제·이동·저널 복구 삭제 실패 처리.** `backend/src/infrastructure/sync_store/{client_disk.rs,client.rs}`에 `remove_local_file_if_present`를 도입해 이미 없는 파일(`TargetNotFound`/`NotFound`)과 실제 삭제 실패(`PermissionDenied`·I/O·심볼릭 링크 등)를 분리했다. ① `apply_single_remote_delete`에서 삭제 실패 시 `local_journal`을 `completed`로 완료하지 않고 `failed`로 기록·오류 반환해 `local_entities` 삭제 확정·커서 전진·권한 복구 후 잘못된 `create` 재생성을 차단했다. ② `apply_single_remote_write`의 `cleanup_moved_source_after_publish`에서 구 파일 제거 실패 시 신규 생성된 목적지 파일을 롤백하고 커서 전진·중복 생성을 차단했다. ③ `recover_incomplete_local_journals`의 `cleanup_superseded_move_source`를 건별 트랜잭션으로 분리하고 구 파일 삭제 실패 시 오류를 전파하며, 구 파일 외부 편집·읽기 불가 시 `recovered_applied` 대신 충돌 격리(`quarantined`)하도록 보강했다(`p0_sync_and_memory_regression` 신규 3건, `verify.py delete/move`).
- [x] **P0 · `/api/ready` Vault 쓰기 장애 감지 및 liveness 분리.** `backend/src/application/web_access/accounts.rs`(`WebAccounts::{is_empty,has_editor}`), `backend/src/state.rs`(`AppState::vault_write_required`, 테스트용 `VaultWriteProbe`), `backend/src/api/health.rs`(`probe_vault_writable`), `docs/specs/api.md`를 갱신했다. 쓰기 필수 구성(호스팅 인증 활성, 기본 로컬 모드 또는 `editor` 계정 포함)에서는 숨김 비-Markdown 임시 파일(`.knowledgeos-ready-probe-*.tmp`, 4KiB 블록 쓰기 + `sync_data` + 즉시 삭제, 실패 시에도 임시 파일 정리)로 권한 거부(`0555`)·용량 부족(`ENOSPC`)·I/O 오류를 `503 not_ready`(`checks.vault = "failed"`)로 감지하고 `/api/health`는 `200 ok`로 분리 유지한다. 모든 정적 계정이 `reader` 전용이고 `hosted_auth`가 비활성화된 읽기 전용 구성에서는 읽기 전용 Vault를 `200 ok`로 허용한다(`health_contract` 신규 3건 + `api::health` 단위 테스트 1건).
- **검증 환경·결과 (Linux x86_64, 비관리자 `uid=1000`, 임시 `postgres:18.7-alpine` 포함)**:
  - `cargo fmt --check` 및 `cargo clippy --locked --all-targets -- -D warnings` (backend·desktop 모두 0 경고 통과)
  - 백엔드 전체 테스트 25개 스위트 **355건 통과** (임시 `postgres:18.7-alpine` 실연동 `hosted_accounts_contract` 4/4 포함; 기존 348건 + 신규 P0 회귀 7건, 실패 0, 무시 0)
  - 데스크톱 전체 테스트 `--include-ignored` **30건 통과**
  - 실바이너리 합성 HTTP 재현: `/tmp/kos-ready.1t1C1f12/verify.py delete` 및 `move` 모두 `apply http error 500`, `file remains True cursor 1`, `outbox 0 []` 확인
  - 비관리자 실바이너리 + 임시 `postgres:18.7-alpine` E2E: 문서 생성 `201`·`/api/ready` `200 ok` → Vault `0555` 후 생성 `500`·`/api/health` `200 ok`·`/api/ready` `503 not_ready`(`vault=failed`) → `0755` 복구 후 `/api/ready` `200 ok`·생성 `201`·잔여 프로브 파일 0건 → DB 중단 시 `/api/health` `200 ok`·`/api/ready` `503 not_ready`(`hosted_auth=failed`) → DB 재기동 후 `200 ok` 확인
  - 격리 4KiB tmpfs 실커널 `ENOSPC` E2E: 공간 가득 채운 상태에서 `/api/health` `200 ok`·`/api/ready` `503 not_ready`(`vault=failed`)·잔여 프로브 파일 0건 → 공간 확보 후 `200 ok` 복구 확인
- **미확인 항목 (이번 범위 제외 · 별도 승인 필요)**:
  - Frontend(`npm run validate` 63건)·Android Galaxy(Debug/Release 각 22건)는 백엔드 전용 변경으로 이번 턴에 재실행하지 않음(직전 `13e0ca5` 기준선 유지)
  - 실제 운영 배포 서버(`/api/ready`·`/api/web/auth-config` 404 상태의 구 배포) 갱신, 실제 Vault·DB·운영 권한·인증·네트워크 변경(별도 승인 전 미진행)
