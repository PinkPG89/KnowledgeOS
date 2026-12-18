# KnowledgeOS TODO

**첫 작업은 웹에서 `.md` 파일을 생성·편집·저장하고 다시 여는 흐름이다.** 기존 Axum 파일 API와 웹 편집기를 활용한다. 제품 목표는 [제품 재설계](docs/product-redesign.md), 이후 구현 순서는 [로드맵](docs/roadmap.md)에 있다.

후속 작업을 시작할 때는 [개발 인수인계](docs/development-handoff.md)에서 기준 커밋, 작업별 진입점과 완료 기준을 확인한다.

## Phase 0 · 확인한 항목

- [x] MailOS의 README·TODO·UPSTREAM·UNKNOWN 구성을 적용하고 현재 설계와 기존 구현 이력을 연결했다.
- [x] KnowledgeOS의 Markdown API, Object 저장 계층, Native 세션 경계와 개발 Compose를 소스에서 확인했다. [기준 상태](docs/hosting-redesign.md#현재-구조)
- [x] Rust 서버 후보 Librarium과 RefMD를 확인했다. CollabMD와 Otter Wiki는 각각 외부 파일 동기화와 Git 이력의 비교 사례로 조사했다. [GitHub 후보](docs/upstream.md)
- [x] 브라우저 UI의 목표 스택을 React/TypeScript로 결정했다. [전환 기준](docs/hosting-redesign.md#브라우저-ui-전환)
- [x] 삼성 노트 수준의 필기 완성도와 사람·AI의 공동 지식 작업 흐름을 제품 목표로 기록했다. [품질 기준](docs/product-redesign.md#품질-검증)
- [x] **Librarium 빌드·기동.** 고정한 `f230bc1`을 격리 환경에서 빌드하고 loopback에서 상태·버전·초기 로그인과 합성 Markdown API를 확인했다. [격리 실행 결과](docs/hosting-redesign.md#격리-실행-결과)
- [x] **Librarium 호스팅 적합성 판정.** 동시 저장 기준을 충족하지 못해 쓰기 서버 채택을 보류했다. [검증 결과](docs/hosting-redesign.md#호스팅-적합성-결과)
- [x] **SilverBullet 3.0.1 격리 검증.** 같은 버전의 동시 저장, 외부 변경 보호, 3방향 병합, 계정별 권한, 한글 검색과 별도 경로 복원이 통과했다. [검증 결과](docs/hosting-redesign.md#silverbullet-301-격리-검증)
- [x] **격리 HTTPS 검증.** 별도 루프백 프록시로 TLS·로그인 쿠키·권한과 조건부 저장을 검증했다. 같은 HTTPS 주소에서 백업 복원을 확인했다. [검증 결과](docs/hosting-redesign.md#로컬-https-프록시-검증)
- [x] **제품 호스팅 결정.** 단일 Axum 백엔드와 PostgreSQL을 채택했다. Baalda와 SilverBullet은 제품 배포 대상에서 제외한다. [서버와 저장소 경계](docs/hosting-redesign.md#서버와-저장소-경계)

## 1. 웹 Markdown 저장

- [x] **기존 웹·Axum 저장 검증.** Chromium과 합성 Vault에서 한글 `.md` 생성·편집·저장, 디스크 내용 일치와 새로고침 후 본문·표 재열람을 확인했다. 외부에서 파일이 먼저 변경되면 서버는 `409`를 반환하고 디스크 파일과 브라우저 초안이 모두 보존됐다. [로컬 실행](docs/development.md#로컬-실행)
- [x] **React 전환 검증.** Chromium에서 Markdown 생성·저장·검색, `409` 충돌과 초안 복구를 확인했다. 같은 로컬 주소에서 Vue PWA를 React 빌드로 업데이트해 기존 딥링크와 IndexedDB 초안이 유지되고 디스크에 저장되는 것을 확인했다. [전환 기준](docs/hosting-redesign.md#브라우저-ui-전환)
- [x] **웹 인증·권한.** 합성 Vault와 루프백 HTTPS의 Chromium에서 미인증 접근 거절, 폴더별 읽기·검색, 편집자의 생성·저장·재열람, 로그아웃 후 차단을 확인했다. `409` 충돌 시 디스크 원본과 계정별 IndexedDB 초안이 보존됐으며 같은 계정으로 로그인해 초안을 복구했다. 운영 Vault 적용 전 확인 항목은 호스팅 완료 조건을 따른다. [로컬 재현](docs/development.md#로컬-실행) · [호스팅 완료 조건](docs/hosting-redesign.md#phase-0-완료-조건)

## Mac mini · macOS 데스크톱 앱

기준 커밋은 `a542ae6`이다. [Mac 앱 실행](docs/development.md#macos-데스크톱-앱) · [디자인 기준](apps/macos/DESIGN.md)

- [x] **첫 UI 구현.** MailOS의 Rust·egui 구조를 참고해 폴더, 문서·검색 결과, Markdown 열람을 연결했다.
- [x] **합성 Vault 검증.** Mac mini에서 하위 폴더 이동, 문서 열기, `⌘F` 한글 검색과 연결 화면 복귀를 확인했다.
- [x] **창 크기와 패키징.** macOS 27.2.1 arm64에서 1160pt와 700pt 창의 화면을 확인했다. arm64 릴리스 `.app` 빌드·로컬 서명 검증, 단위 테스트 3건과 Clippy가 통과했다.
- [x] **Obsidian Vault 복제 리허설.** Mac 기본 Bash에서 이전 스크립트의 복사 오류를 수정했다. 합성 Vault의 노트·PNG·PDF·Canvas·Bases 파일 8개를 바이트 단위로 대조했다.
- [x] **Mac에서 노트 작성과 저장.** Mac mini에서 로컬 Axum과 합성 Vault(`reader`·`editor`)를 연결해 허용 폴더·한글 검색·읽기 전용 차단·로그아웃과 한글·공백 경로 `.md` 생성·편집·`⌘S` 저장·재열람을 검증했다. YAML frontmatter와 링크 원문을 보존하고, `base_hash` `409` 충돌 시 디스크 원본과 Mac 초안을 모두 유지하며 앱 재실행 후 초안을 복구한다. 단위 테스트 10건, 로컬 Axum 통합 테스트 1건, Clippy와 arm64 `.app` 패키징이 통과했다.
- [ ] **다음 · 노트 연결과 첨부.** 상대 Markdown 링크, `[[wikilink]]`와 제목 앵커, 백링크, `![[첨부]]`의 이미지·PDF를 사본에서 검증한다. 경로가 모호한 동명 노트는 선택할 수 있게 표시한다. _(Linux 서버 구현·계약·라이브 Axum 통합 검증 완료, Mac mini 실기기·arm64 `.app` 확인 대기)_
- [ ] **Vault 정리와 전환 검증.** 폴더 생성, 이동·이름 변경 시 링크 갱신, 휴지통 복원을 검증한다. Ubuntu에 호스팅한 사본을 Mac에서 HTTPS로 열어 대표 작업을 반복하고, 원본으로 되돌리는 절차를 확인한다. _(Linux 서버 폴더 생성·이동/링크 갱신·휴지통 복원 API·Mac 앱 연결 및 통합 검증 완료, Ubuntu HTTPS 사본의 Mac 실기기 리허설 대기)_ [Obsidian 대체 완료 기준](docs/obsidian-vault-migration-plan.md#obsidian-대체-완료-기준)

## 2. 서버와 웹 확장

- [x] **PostgreSQL과 Object API 저장 계약.** 노트 ID(`ObjectId`), `revision`, 계정 권한(`owner_account`/`scope_root`), 재전송 중복 방지(`Idempotency-Key`), DB·원본 파일 부분 실패 처리와 공통 백업·복구 지점을 정했다. 격리 `postgres:18.7-alpine`과 Axum에서 합성 Ink 게시·재전송 중복 방지·권한 차단·`pg_dump` 및 원본 파일 별도 경로 복구(`reconcile`)와 React Object 열람 UI를 검증했다. [저장 계약](docs/object-storage-contract.md) · [서버와 저장소 경계](docs/hosting-redesign.md#서버와-저장소-경계)
- [x] **AI 근거 확인.** Axum `POST /api/ai/drafts`·`POST /api/ai/drafts/accept`와 React AI 근거 초안 패널에서 허용된 Markdown·Ink Object 원본만 인용해 초안을 만들고(비공개 범위 차단), 사용자가 채택한 노트를 저장 직후 검색으로 다시 찾을 수 있음을 검증했다. [제품 흐름](docs/product-redesign.md#첫-사용-흐름)
- [ ] **내장 MCP 읽기 연동 · 후속 후보.** 현재 Axum에 MCP 서버가 연결되어 있지 않다. 대상 클라이언트의 연결 방식과 인증을 확인한 뒤 합성 Portable Vault에서 권한이 제한된 검색·문서 조회를 검증한다. [내장 MCP 인수인계](docs/development-handoff.md#내장-mcp) · [기존 E02 계획](docs/incremental-implementation-plan.md#e02-remote-ai-read-adapter)

## 3. Galaxy 앱 · 삼성 노트 대체

- [x] **Ink `I00` Kotlin/JVM 검증.** Kotlin encoder가 생성한 JSON과 기존 Rust fixture가 같고, 기존 Rust decoder가 두 문서를 같게 복원했다. Mac에서 격리 실행했다. [Ink 로드맵](docs/ink-knowledge-object-prototype-plan.md#i00--contract-fixture)
- [ ] **다음 · Galaxy에서 한 장 필기.** Jetpack Ink로 S펜 입력을 기록하고 오프라인 저장·앱 재실행 후 같은 획을 복원한다. 손바닥 오입력과 필기 반응을 실기기에서 확인한다. _(Linux Docker에서 Jetpack Ink 1.0.0 앱 구현, 오프라인 원자 저장·복원·손바닥 차단·지우개/Undo/Redo 단위 테스트 7건, `ink-contract:verifyInkFixture` 및 Debug APK 빌드 완료 — Galaxy Tab 실기기 S펜 체감·비행기 모드 강제 종료 검증 대기)_
- [ ] **동기화와 재열람.** 재전송 후에도 노트가 한 건만 저장되고 Galaxy·Mac·웹에서 같은 노트 ID, revision과 필기 원본을 확인한다. _(Linux에서 Galaxy `Idempotency-Key` 동기화 클라이언트·루프백 재전송 테스트 및 웹 React Ink v1 프리뷰 정렬 완료 — 실기기 Galaxy↔서버↔Mac↔웹 교차 확인 대기)_ [Ink 검증 기준](docs/hosting-redesign.md#후속-ink-검증-기준)
- [ ] **일상 필기와 PDF 주석.** 여러 페이지, 지우개·올가미·실행 취소를 검증한다. PDF는 원본과 주석을 보존하고 공유용 PDF로 내보낸다.
- [ ] **기존 노트 이전과 검색.** 삼성 노트에서 내보낸 PDF 사본을 가져오고 SDOCX 샘플의 복원 범위를 확인한다. 한국어 필기 검색과 텍스트 변환을 검증한다. [삼성 노트 대체 완료 기준](docs/product-redesign.md#삼성-노트-대체-완료-기준)
