# KnowledgeOS TODO

**첫 작업은 웹에서 `.md` 파일을 생성·편집·저장하고 다시 여는 흐름이다.** 기존 Axum 파일 API와 웹 편집기를 활용한다. 제품 목표는 [제품 재설계](docs/product-redesign.md), 이후 구현 순서는 [로드맵](docs/roadmap.md)에 있다.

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

## 2. 서버와 웹 확장

- [ ] **PostgreSQL과 Object API 저장 계약.** 노트 ID, revision, 권한과 원본 파일 참조, 백업·복구 범위를 정한다. 합성 fixture로 Axum의 게시·조회와 웹 열람을 검증한다. [서버와 저장소 경계](docs/hosting-redesign.md#서버와-저장소-경계)
- [ ] **AI 근거 확인.** 웹에서 허용된 원본을 인용해 초안을 만들고, 사용자가 채택한 내용을 다시 찾을 수 있는지 확인한다. [제품 흐름](docs/product-redesign.md#첫-사용-흐름)

## 3. Galaxy 앱

- [ ] **Ink `I00` 후속.** Android encoder와 Rust decoder의 fixture 호환성을 검증한다. [Ink 로드맵](docs/ink-knowledge-object-prototype-plan.md)
- [ ] **S펜 캡처·동기화.** Galaxy에서 필기와 오프라인 복구를 검증하고, 동일 저장 요청을 재전송해도 웹에 노트 한 건과 같은 revision이 표시되는지 확인한다. [Ink 검증 기준](docs/hosting-redesign.md#후속-ink-검증-기준)
