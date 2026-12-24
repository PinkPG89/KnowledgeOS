# KnowledgeOS TODO

제품은 **Local-first 및 공통 macOS·Windows·Linux 데스크톱** 방향으로 확장한다. 현재 실행 기준과 작업 진입점은 [개발 가이드](docs/guides/development.md), 설계는 [아키텍처](docs/architecture/overview.md)와 [데이터·동기화 계약](docs/architecture/data-and-sync.md), 단계별 완료 조건은 [로드맵](docs/product/roadmap.md)을 따른다. 체크는 소스 구현 및 해당 검증을 실제 확인한 항목에만 적용한다.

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
