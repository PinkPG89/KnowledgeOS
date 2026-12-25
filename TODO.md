# KnowledgeOS TODO

제품은 **Local-first 및 공통 macOS·Windows·Linux 데스크톱** 방향으로 확장한다. 현재 실행 기준과 작업 진입점은 [개발 가이드](docs/guides/development.md), 설계는 [아키텍처](docs/architecture/overview.md)와 [데이터·동기화 계약](docs/architecture/data-and-sync.md), 단계별 완료 조건은 [로드맵](docs/product/roadmap.md)을 따른다. 체크는 소스 구현 및 해당 검증을 실제 확인한 항목에만 적용한다.

**Codex·Antigravity CLI 인계** — 공유 기억과 플랫폼 지원 작업은 [7절](#shared-memory-handoff)에서 시작한다.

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

- [x] **Galaxy 다중 노트·동기화.** `apps/galaxy`에 다중 Markdown/Ink app-private 저장소(`LocalVaultRepository`, 로컬 한글 검색·영속 outbox·충돌 보존·재시작 복원), 공통 `/api/sync/v1/*` 양방향 동기화 엔진(`PortableVaultSyncEngine`, Release 평문 HTTP 차단·`resnapshot_required` 자동 복구)과 `VaultLibraryPanel` UI를 구현하고 Debug/Release 단위 테스트·Release APK·`lintRelease`로 검증했다.
- [x] **PWA 오프라인 자료.** `frontend/src/services/offlineSyncStore.ts`(계정·origin·Vault별 격리 IndexedDB, `QuotaExceededError` 시 기존 자료 보존, 로컬 한글 검색, 로그아웃 시 기기 폐기·캐시 정리)와 `syncClient.ts`(공통 `/api/sync/v1/*` 동기화·충돌 보존·`resnapshot_required` 복구), `OfflineSyncPanel.tsx` UI를 구현하고 Vitest·`npm run validate`(14개 파일 55건, PWA 검증)로 확인했다.
- [ ] **교차 기기 검증.** Galaxy·Mac·Windows·웹에서 같은 노트 ID, 확정 revision과 원본 hash를 확인한다.
- [x] **일상 필기와 PDF 주석.** `InkCanvasController`에 다중 페이지(추가·전환·삭제·실행 취소/재실행·직렬화)와 올가미(`Lasso` 다각형 선택·이동·삭제), `PdfAnnotationStore`(PDF 원본 바이트 변형 없이 SHA-256 보존 + 주석 오버레이 연결)와 `SharePdfExporter`(다중 페이지 벡터 PDF 1.4 스트림 저장), `NoteScreen` SAF `CreateDocument` 저장·취소/오류 처리를 구현하고 Debug/Release 단위 테스트와 Release APK로 검증했다. (실기기 저장 PDF 외부 뷰어 재열람은 `Galaxy 실기기`에서 확인.)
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

점검 기준 최신 산출물:
- **Archify 최신 산출물** (`2026-12-24 22:57~22:58`): `.archify/architecture-knowledgeos-overview-20261224-225258/` (`candidate.json`, `knowledgeos-architecture.html`, `knowledgeos-architecture.finalize-summary.json`, `review-2/knowledgeos-architecture.browser-check.json`) — 모든 코드 인용(`sources`/`citations`) 파일·라인 정합성은 유효하나 헤드리스 브라우저 검증 게이트(`browser-check`)는 미통과 상태.
- **Graphify 최신 산출물** (`2026-12-24 22:53`): `graphify-out/` (`GRAPH_REPORT.md`, `graph.json`, `graph.html`, `build.py`) — 총 246개 파일, 3,469 노드, 5,808 엣지(EXTRACTED 59% / INFERRED 41%), 139개 커뮤니티, 고립 노드 471개.

### 6.1 코드베이스 보안 취약점 및 하드닝 TODO

- [ ] **[High] 백엔드 Rate Limiter의 `X-Forwarded-For` 헤더 스푸핑 우회 차단.** `backend/src/api/web_session.rs`(`client_rate_limit_key`, L511–L531)가 신뢰 프록시 검증 없이 `X-Forwarded-For`의 첫 번째(`split(',').next()`) 값을 무조건 신뢰한다. Nginx `$proxy_add_x_forwarded_for` 앞단에 클라이언트가 매 요청 무작위 `X-Forwarded-For`를 주입하면 `(계정 ID, IP)` 기반 백엔드 Rate Limiter를 우회할 수 있다. 신뢰 프록시 환경 변수(또는 `$remote_addr` 단일 헤더 덮어쓰기)와 계정 ID 단독 실패 버킷을 병행 적용한다.
- [ ] **[Medium] 회원가입(`POST /api/web/register`) 및 초대 조회(`GET /api/web/invites/{token}`) Rate Limit·동시성 보호 추가.** `docker/nginx.conf`(L24–L44)와 `deploy/k3s/configmap.yaml`(L48–L68)의 `knowledgeos_login`(`10r/m`) 및 백엔드 Argon2id 동시성 세마포어가 `/api/web/session`에만 걸려 있다. `POST /api/web/register`는 Argon2id 해싱을 수행하므로 무제한 요청 시 CPU/메모리 고갈 DoS가 가능하고 `GET /api/web/invites/{token}`은 토큰 열거 시도에 노출된다. Nginx Rate Limit 영역과 백엔드 검증 세마포어/버킷을 두 경로에도 동일하게 적용한다.
- [ ] **[Medium] `PgAuthStore` 최대 활성 PostgreSQL 커넥션 상한(Bounded Pool) 강제.** `backend/src/infrastructure/web_account_pg.rs`(`checkout`/`checkin`, L251–L280)가 유휴 반환 풀(`MAX_IDLE_PG_CONNECTIONS = 8`)만 제한하고 유휴 커넥션이 비었을 때는 새 TCP+TLS 연결을 무제한 생성한다. 동시 요청 급증 시 PostgreSQL `max_connections` 고갈을 막기 위해 `Semaphore` 기반 총 활성 커넥션 상한과 획득 타임아웃을 추가한다.
- [ ] **[Medium] 프론트엔드 Nginx 보안 헤더 및 초대 토큰 URL 노출 제거.** `docker/nginx.conf`와 `deploy/k3s/configmap.yaml` 응답에 `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer` 헤더가 없다. 특히 `/?invite=<token>` 링크 진입 시 `Referer` 헤더나 브라우저 히스토리에 1회용 토큰이 남지 않도록 보안 헤더를 추가하고 `frontend/src/react/workspace/WebWorkspace.tsx`에서 초대 토큰 파싱 직후 `window.history.replaceState`로 쿼리 파라미터를 즉시 제거한다.
- [ ] **[Low-Medium] 초대 가입(`register_with_invite`) 시 DB 커밋과 개인 폴더(`users/<id>`) 생성 원자성 보강 및 PG TLS 호스트명 검증 점검.** `backend/src/api/web_session.rs`(L321–L334)는 DB에서 초대를 먼저 소비·커밋한 뒤 `ensure_user_folder`를 실행해 디스크 오류 시 폴더 없는 활성 계정이 남을 수 있으므로 폴더 선행 생성(또는 첫 쓰기 시 지연 보장)으로 순서를 보강한다. 아울러 `backend/src/infrastructure/pg_tls.rs`의 `SslMode::Require`를 사설 CA 환경에서 호스트명/SAN까지 강제하는 `SslMode::VerifyFull`(또는 `rustls` 검증기)로 상향 검토한다.

### 6.2 코드베이스 슬롭코드 · 죽은 코드 · 구조 부채 정리 TODO

- [ ] **[High / Dead Code] `PgAuthStore` 전환 후 방치된 구형 30초 풀스캔 캐시 코드(~175줄) 삭제.** Graphify `Community 26`에서 분리 포착된 `backend/src/infrastructure/web_account_pg.rs`(L28–L31, L1361–L1534)의 `LiveWebAccounts`, `HostedAccountSource`, `load_web_accounts`, `fetch_password_accounts`, `RELOAD_TTL_ENV`와 `backend/src/state.rs`(L40, L108–L123, L232)의 `with_live_web_accounts`는 온디맨드 `PgAuthStore` 도입 이후 어디에서도 호출되지 않는 죽은 코드다(`pub` 가시성으로 인해 컴파일러 `dead_code` 경고가 억제됨). 정적 JSON 모드는 `config.web_accounts` 직접 참조로 단순화하고 구형 캐시 래퍼를 제거한다.
- [ ] **[Medium / God Nodes & 중복] 호스팅 인증 모듈 분할 및 테스트 더블(`InMemoryHostedAuthStore`) 분리.** Graphify God Nodes 상위권인 `PgAuthStore`(`web_account_pg.rs`, 1,534줄), `HostedAuthStore`+`InMemoryHostedAuthStore`(`hosted.rs`, 1,493줄), `ApiError`(`api/error.rs`, 1,127줄 · 60 edges)가 단일 파일에 과도하게 집중되어 있다. 검증·권한 교집합·마지막 관리자 보호 규칙을 공통 도메인 헬퍼로 통합해 `PgAuthStore`와 `InMemoryHostedAuthStore` 간 중복을 제거하고, 약 580줄의 `InMemoryHostedAuthStore`는 테스트 지원 모듈(`#[cfg(test)]` 또는 테스트 전용 feature/모듈)로 분리해 프로덕션 바이너리 비대화를 줄인다.
- [ ] **[Low-Medium / AI 주석 슬롭] 기초 문법 해설형 AI 교과서 주석 정리.** `backend/src/config.rs`(L13–L15, L65–L72), `backend/src/main.rs`(L46–L50, L66–L67, L307–L318), `backend/src/state.rs`(L30–L37), `backend/src/lib.rs`(L3–L11), `backend/src/api/error.rs`(L41–L42), `backend/src/infrastructure/markdown_writer.rs`(791줄 중 주석 137줄)에 `#[derive(Clone, Debug)] 매크로 설명`, `? 연산자 문법 설명` 등 불필요한 AI 생성형 문법 해설 주석이 남아 있다. 보안·도메인 불변 조건 중심의 간결한 문서 주석으로 정리한다.
- [ ] **[Low / 이식성 슬롭] 운영 스크립트의 사용자 홈 절대 경로 하드코딩 제거.** `deploy/k3s/manage-npm-route.py`(L18)의 `KUBECTL = "/home/laevateinn/.local/bin/kubectl"` 하드코딩을 `os.environ.get("KUBECTL") or shutil.which("kubectl")` 방식으로 교체한다.

### 6.3 Archify · Graphify 산출물 자체 취약점 및 저장소 위생 TODO

- [x] **[High / Artifact XSS] `graphify-out/graph.html` 저장형 DOM XSS 및 제네릭 식별자 깨짐 수정.** 별도 산출물 저장소(`KnowledgeOS-Artifacts`)로 이관하면서 `graphify/build.py` 및 `scripts/sync-from-knowledgeos.sh`에 `showInfo()`/`LEGEND` 무이스케이프 `innerHTML`·인라인 `onclick`을 `textContent` 기반 DOM API로 자동 치환하는 보안 후처리를 적용했다.
- [ ] **[Medium / Supply Chain] `graphify/latest/graph.html` 미고정 외부 CDN(`unpkg.com`) 제거 또는 버전 고정 + SRI·CSP 적용.** `<script src="https://unpkg.com/vis-network/standalone/umd/vis-network.min.js">`가 버전 고정과 `integrity`(SRI) 해시, `Content-Security-Policy` 없이 로드되어 오프라인/폐쇄망 열람이 불가능하고 외부 CDN 공급망 오염에 노출된다. 로컬 번들 인라인 또는 정확한 버전 고정 + `integrity`/`crossorigin` + CSP 메타 태그를 적용한다.
- [ ] **[Low / 검증 미완] Archify 최신 산출물 `browser-check` 검증 완료(Mac mini 권장).** 리눅스 AppArmor userns 제한으로 미통과했던 `browser-check`를 `KnowledgeOS-Artifacts` 저장소를 통해 Mac mini 환경에서 재검증한다.
- [x] **[Low / 저장소 위생 & 그래프 노이즈] 메인 저장소에서 `.archify/`·`graphify-out/` 제거, `.gitignore` 차단 및 산출물 저장소 분리(`KnowledgeOS-Artifacts`).** 메인 저장소에 추적되어 있던 `.archify/`·`graphify-out/`(약 16.5만 줄)을 제거 및 `.gitignore`로 차단하고, 최신 확정 산출물(절대 경로가 포함된 receipt·`review-*`·`cache/` 제외)을 `https://github.com/PinkPG89/KnowledgeOS-Artifacts.git`으로 완전 이관했다. `graphify/build.py`도 기본 프로덕션 코드 전용 추출(`--include-tests` 선택)로 분리했다.

<a id="shared-memory-handoff"></a>
## 7. 공유 기억과 멀티플랫폼 지원 인계

**기준** 2026-12-25, `main` · `f95767f`. [아키텍처 감사 보고서](docs/architecture/shared-memory-audit-2026-12-25.md)의 8절에 재실행 명령, 9절에 완료 기준이 있다. 시작할 때 `git status --short`와 `git log -1 --oneline`으로 현재 상태를 대조하고 기존 미커밋 변경을 보존한다.

**유지할 원칙** 사용자와 에이전트는 같은 권한 범위의 지식을 공유한다. 단일 Rust/Axum 코어, Portable Markdown·Object 원본, Local-first, REST·MCP와 기존 클라이언트를 유지한다. AI 없이도 노트를 작성·검색·편집할 수 있어야 한다. Codex와 Antigravity는 독립 하네스를 유지하고 Herdr는 터미널과 원격 접근을 맡는다. KnowledgeOS에 작업 배정이나 세션 실행 기능을 추가하지 않는다.

**검증 기준선** 백엔드 328건 통과 집계 중 PostgreSQL 실연동 1건은 설정 부재로 건너뛰었다. 합성 계정 간 MCP 인계와 Linux의 중앙 서버·두 LocalCore 통합 테스트가 통과했다. 실제 하네스 간 이관과 플랫폼별 실기기 검증은 별도다.

### 7.1 공유 기억 후속 작업

- [ ] **P0 · 첫 작업** 합성 Vault에서 최초 연결 시 동일 경로의 서로 다른 본문, 미전송 편집이 있는 상태의 `resnapshot_required`를 회귀 테스트로 재현한다. `apps/desktop/src/sync.rs`와 `backend/src/infrastructure/sync_store/client.rs`를 대조하고 양쪽 본문·outbox·충돌 상태가 보존되는지 확인한다.
- [ ] **P0 · 장애 복구** 파일 교체 전후 강제 종료와 재시작을 시험한다. 선행 journal과 receipt 복구를 검증하고 원본·첨부·Object·권한·실제 sync 상태를 격리 환경에 복원해 hash와 재접속 결과를 비교한다.
- [ ] **P0 · 신뢰 경계** 에이전트의 인계 작성과 지식 승인을 분리한다. search·fetch의 발췌와 본문에 동일한 민감 정보 정책을 적용하고 문서 속 지시가 실행 권한으로 해석되지 않는지 검증한다.
- [ ] **P1 · 기억 분류와 이력** 기존 노트를 유지하며 Semantic·Episodic·Procedural·Decision·Working·Handoff를 선택적 메타데이터로 구분한다. 인증된 작성자, 출처, 전후 hash, 승인·만료·대체·철회 상태를 추적한다.
- [ ] **P1 · 검색** 감사 보고서 5~6절의 제한 계정 점수 0과 외부 편집 후 오래된 발췌 문제를 회귀 테스트로 고정한다. 권한 범위 안에서 관련성, 유효성, 중복 제거와 응답 예산을 검증한다.
- [ ] **P1 · 실제 이관** 5절의 [공유 인계 절차](docs/guides/development.md#codex와-antigravity의-프로젝트-인계)로 별도 계정에서 작성·인수·갱신·오래된 hash 거부·새 세션 재열람을 확인한다.
- [ ] **P2 · 규모 검증** 문서 수와 동시 접속을 늘려 지연, CPU·RSS, 색인 지연, 응답량과 실제 입력 토큰을 측정한다.

### 7.2 클라이언트 호환성 확인

- [ ] **macOS·Windows·Linux** 1~2절의 공통 데스크톱 회귀 항목을 OS별로 검증한다. 오프라인 한글 작성·검색·재시작·재연결·충돌 해결 결과를 각각 기록한다.
- [ ] **Android/Galaxy** 4절의 모바일 동기화와 함께 S펜·Ink 원본, 오프라인 저장, 강제 종료 후 복원과 재동기화를 실기기에서 확인한다.
- [ ] **Web PWA·iOS/iPadOS** 기존 PWA로 iPhone·iPad Safari와 홈 화면 실행을 각각 시험한다. 로그인, 선택 자료 오프라인 보관·편집, 재연결, 계정 전환 시 격리를 검증한다. iOS 네이티브 앱은 현재 미구현이며 신규 개발 여부는 별도 결정한다.

각 작업 후 [인계 기록 규칙](docs/guides/development.md#작업-인계-기록-규칙)에 따라 변경 파일·명령·검증 환경·결과·미확인 항목을 남기고 검증된 항목만 체크한다.
