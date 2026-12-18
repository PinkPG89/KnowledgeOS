# KnowledgeOS 호스팅 재설계안

- 상태: 중앙 서버 채택 및 후보 격리 검증 이력 (2026-12-18 갱신)
- 결정 2026-12-10 · [ADR-011](decision-record.md#adr-011-단일-axum-백엔드와-postgresql을-사용한다)

이 문서는 중앙 서버·DB 선정 근거와 격리 검증 이력을 보존한다. Local-first 실행 구성과 동기화 계약의 현재 설계는 [아키텍처](architecture.md) 및 [데이터 모델](data-model.md)을 따른다.

## 결론

**하나의 KnowledgeOS Rust/Axum 코드베이스가 Markdown, Ink·Voice, Secure Vault와 governed retrieval을 담당한다.** 중앙 서버 DB는 **PostgreSQL**, 웹은 **React/TypeScript**다. 데스크톱 로컬 실행에서는 같은 코어와 SQLite를 사용하도록 확장한다. Baalda와 SilverBullet의 배포는 제품 범위에서 제외한다. SilverBullet과 Librarium의 격리 검증은 동시 저장·권한·복구 설계에 참고한다. [SilverBullet 결과](#silverbullet-301-격리-검증) · [Librarium 결과](#호스팅-적합성-결과)

## 현재 구조

| 영역 | 저장소에서 확인한 내용 | 재설계의 기준 |
| --- | --- | --- |
| 브라우저 | React/TypeScript PWA가 파일 트리, 검색, CodeMirror 편집, IndexedDB 초안 복구를 제공한다. | 기존 Vue의 딥링크와 저장 형식을 유지하고, 운영 Vault 적용 시 인증과 경로별 권한을 검증한다. [현재 UI 설계](frontend-components.md) |
| Markdown | Axum이 read/create/update, Tree, Search를 제공한다. 업데이트는 `base_hash`를 검사하고 원자적으로 교체한다. | 기존 상대 경로와 API 계약, 브라우저 draft, 무손실 충돌 처리를 기준군으로 둔다. [라우터](../backend/src/api/mod.rs) · [파일 API](../backend/src/api/files.rs) |
| 검색 | `AppState`가 Markdown 인덱스를 기동 시 Vault와 대조한다. Object 검색 계층은 별도의 SQLite 인덱스를 사용한다. | 파일과 Object 원본, 재생성할 검색 데이터, 복구에 필요한 보안 상태를 구분한다. [상태 초기화](../backend/src/state.rs) · [Object 인덱스](../backend/src/infrastructure/object_index.rs) |
| Object·Ink | Object manifest와 blob 저장 모듈, Ink strict parser·fixture, retrieval application 기반에 PostgreSQL Object 게시·조회·reconcile API 및 AI 근거 초안 API를 연결했다. | 브라우저 Markdown 기능과 독립적으로 Object 원본·캡처 계약을 검증한다. [Object 저장소](../backend/src/infrastructure/object_store.rs) · [Ink 계약](../backend/tests/ink_document_contract.rs) |
| 세션·호스팅 | 루트 Compose는 backend를 loopback에 게시한다. Markdown 파일·Tree·Search는 웹 세션과 계정별 폴더 권한을 적용한다. Native 프로비저닝은 기존 로컬 세션 경로를 사용한다. | 운영 접속 경로에서 실제 계정과 경로별 권한을 확인한다. [Compose](../compose.yaml) · [웹 API 계약](api.md#웹-세션과-markdown-권한) |

기존 Docker 운영 주소는 [Docker 실행 문서](docker.md)에 기록돼 있다. 이 제안의 기준은 저장소와 upstream 소스이며 실제 운영 접속 경로와 활성 writer는 전환 검토 시 확인한다.

## 서버와 저장소 경계

다음은 중앙 서버의 논리 구성이다. 데스크톱과 Galaxy의 로컬 자료는 [동기화 계약](data-model.md)에 따라 중앙 서버와 교환한다. 서버는 모든 요청에 인증, Vault 권한과 governed retrieval 정책을 적용한다.

```mermaid
flowchart TD
    User["브라우저 · React/TypeScript"] --> Api
    Desktop["공통 데스크톱 · 로컬 코어"] <-->|"HTTPS 동기화 (설계)"| Api
    Capture["Galaxy · Ink/Voice"] --> Api
    Agent["AI 클라이언트"] --> Api
    subgraph Server["KnowledgeOS · Rust/Axum"]
        Api["API · 인증 · 권한"] --> Markdown["Markdown 조회 · 편집 · 검색"]
        Api --> Core["Object 저장 · 동기화"]
        Api --> Broker["Governed Retrieval · 감사"]
    end
    Markdown --> Vault["Portable Markdown Vault"]
    Core --> Objects["Object 저장소 · manifest · 원본 media"]
    Core --> Db["PostgreSQL · revision · 동기화 상태"]
    Vault --> Publish["공개 승인된 사본"]
    Publish --> Static["선택적 정적 사이트"]
```

- **Portable Markdown.** 기존 폴더 구조와 파일을 원본으로 유지한다. 같은 물리 Vault에서는 쓰기 서비스 하나를 지정한다. 기기마다 독립된 로컬 사본을 보관하고 동기화로 조율한다. 외부 편집과 서버의 동시 쓰기는 충돌 검증을 통과한 경로에서만 연다. 조회·검색은 권한에 맞춰 제공한다.
- **Knowledge Object와 Secure Vault.** 안정적인 `ObjectId`, manifest, 원본 blob 계약을 기준으로 한다. 원격 AI는 권한과 감사가 적용된 governed retrieval 경로를 사용한다. [Secure RAG 설계](secure-rag-architecture-decision.md)
- **PostgreSQL.** 노트 revision, 권한과 기기 간 동기화에 필요한 상태를 관리할 제품 DB다. 현재 서버의 구현은 [Object 저장 계약](object-storage-contract.md)을 따른다. 범용 revision·변경 로그, 로컬 SQLite 영속 상태와 동기화의 상세 목표는 [데이터 모델](data-model.md)에 정의한다.
- **문서 공개.** 필요할 때 승인된 Portable Markdown의 사본과 허용된 첨부로 정적 사이트를 만든다. 게시 대상에 포함된 링크·검색 결과·첨부를 검토한다. 개인 Vault와 공개 사이트의 저장 경로를 분리한다.
- **복구.** PostgreSQL과 원본 파일·Object manifest·blob의 일관된 복구 지점을 정의한다. 원본 복원 후 인덱스를 재구축하고 DB의 파일 참조와 권한을 대조한다. 배포 전환 시 이전 writer를 정지한 뒤 새 writer를 활성화하고, 롤백 시에도 두 writer의 쓰기가 겹치지 않게 한다. [Git 백업 정책](git-backup.md)

## 브라우저 UI 전환

첫 구현 범위는 브라우저에서 Markdown을 생성·편집·저장하고 다시 여는 흐름이다. 기존 Vue 편집기로 확인한 동작을 기준으로 React를 기본 진입점으로 전환했다. Galaxy의 필기·오프라인 저장 및 최초 게시 구현은 이후 추가됐다. 현재 개발 순서는 [로드맵](roadmap.md)을 따른다. [제품 구현 순서](product-redesign.md#구현-순서)

React 전환 검토 당시 개발자 경험과 공개 구현 사례를 조사했다. React를 선택하면 사용 경험이 있는 개발자와 공개 구현 사례를 찾을 수 있는 범위가 넓어진다. 전환 비용은 Vue 컴포넌트와 Pinia 상태, 라우팅, PWA 생명주기의 이식 및 회귀 검증이다. [Stack Overflow Developer Survey 2026](https://survey.stackoverflow.co/2026/technology/data)

1. 기존 Axum Markdown REST API로 문서 열기·편집·저장을 React에서 검증한다. 기존 TypeScript API 클라이언트는 요청·응답 계약이 맞는 부분을 재사용한다. CodeMirror 6와 IndexedDB 저장 모듈은 현재 동작을 기준으로 연결한다.
2. 기존 `/files/…` 딥링크, `base_hash` 저장 충돌, 같은 origin에서 Vue로 작성한 IndexedDB 초안 복구를 확인한다. 파일 트리·검색 및 모바일 한글 입력 동작을 비교한다.
3. 기존 설치형 PWA가 React 빌드로 업데이트되는 흐름에서 초안·딥링크·오프라인 앱 로딩을 확인한다.

2026-12-11 Chromium과 합성 Vault에서 React 빌드의 파일 생성·저장·검색과 디스크 내용을 검증했다. 저장 충돌 시 서버 파일과 브라우저 초안이 보존됐다. 같은 로컬 주소에서 Vue PWA를 React 빌드로 업데이트해 딥링크와 IndexedDB 초안을 복구하고 저장했다. 운영 Vault 적용과 사용자 권한 검증이 남아 있다.

## 대안

| 대안 | 이점 | 비용과 선택 조건 |
| --- | --- | --- |
| **기존 Rust/Axum + PostgreSQL + React · 채택** | 기존 API·draft 저장소·검색·Vault 정책을 재사용한다. 단일 애플리케이션에서 Markdown과 Object의 권한을 적용한다. | 사용자 인증, Ink Object API와 PostgreSQL의 저장·복구 계약을 구현한다. |
| **SilverBullet Markdown 호스팅 + Rust/Axum 코어 · 검증 이력** | 디스크의 Markdown과 계정별 권한, 조건부 저장·병합을 제공한다. | 두 서버의 권한과 Markdown 쓰기 경로를 함께 운영해야 한다. |
| **별도 Markdown 협업 서비스** | 실시간 공동 편집이 제품 요구가 될 때 검토할 수 있다. | 추가 인증·WebSocket·복구 경로가 생긴다. Portable Vault의 원본 보존과 동시 수정 검증이 선행돼야 한다. |
| **KnowledgeOS + 읽기 전용 정적 공개** | 승인 문서의 공개 경로를 작게 유지한다. | 별도 편집·동기화 기능은 제공하지 않는다. 목표가 문서 공개일 때 선택한다. |

## Phase 0 격리 PoC

1. **소스와 환경 고정.** `cyrex562/librarium`의 `f230bc11f11979d8fde0c24e570d53dcd830f853`을 별도 작업 경로에 checkout한다. 공식 Dockerfile로 소스 빌드하고 얻은 이미지 ID를 기록한다. 검증용 Compose는 별도 데이터 볼륨을 사용하고 컨테이너의 `8080`을 비어 있는 loopback 포트에만 연결한다. 공식 Compose의 인증 설정을 유지하고 테스트 JWT 서명 키는 Git 밖에서 관리한다. [공식 Dockerfile](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/Dockerfile) · [공식 Compose](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/docker-compose.yml)
2. **기동과 로그인.** `GET /api/health`, `GET /api/version` 응답과 관리자 로그인 및 초기 비밀번호 변경을 확인한다. 테스트용 일반 사용자에게 Vault별 읽기·편집 권한을 부여해 미인증·권한 밖 요청과 허용된 요청을 비교한다. [Librarium REST·WebSocket API](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/docs/API.md)
3. **합성 Vault 연결.** 한글·공백 경로, 동명 노트, YAML frontmatter, `[[wikilink]]`, 이미지·PDF를 포함한 사본을 컨테이너 내 `/data/vaults` 하위로 등록한다. 최초 탐색·검색 후 경로와 SHA-256을 대조한다. 웹 저장과 외부 편집을 각각 시도하고, 같은 부분을 수정했을 때 양쪽 편집을 복구할 수 있는지 확인한다. [공식 배포 가이드](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/docs/DEPLOYMENT.md#docker)
4. **복원과 클라이언트 계약.** 서버 재시작과 별도 경로에 복원한 후 경로·본문·첨부·검색·계정 권한을 비교한다. 백업 범위에는 Markdown·첨부, SQLite 사용자·권한 상태, 복구에 필요한 설정을 포함한다. React에 필요한 로그인·갱신·목록·검색·읽기·저장·충돌 응답을 API로 확인한다. [검증 표](unknown.md)

### 격리 실행 결과

2026-12-08에 `f230bc11f11979d8fde0c24e570d53dcd830f853`의 소스를 Linux amd64에서 확인했다. upstream Dockerfile은 Rust 1.90과 Rust 1.92를 요구하는 잠금 의존성 간 버전 불일치로 실패했다. 격리 Dockerfile의 빌드 이미지만 `rust:1.92-slim-bookworm`으로 변경하고 `cargo build --locked --jobs 6 --profile release-fast --bin librarium --no-default-features`로 성공했다. `--no-default-features`는 upstream의 Typst 미리보기·PDF 내보내기 제외 옵션이다. [upstream Dockerfile](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/Dockerfile) · [빌드 옵션](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/README.md)

- 이미지 `sha256:e7f57a001b6c8be83c168768bd63b32f7f7222ed65ac5fe46bb3f5d17c313b5d`. `/api/version`은 `0.102.31`과 `git_hash: unknown`을 반환했다. 소스 커밋은 빌드 전에 checkout에서 확인했다.
- 사용자 권한 컨테이너에서 읽기 전용 루트, 합성 데이터 마운트와 loopback을 사용했다. 상태 확인, 미인증 `401`, 초기 관리자 비밀번호 변경과 토큰 갱신이 통과했다.
- 한글 경로의 Markdown과 YAML frontmatter 조회, 한글 검색, 미공유 사용자 차단, 열람 권한의 읽기 허용·쓰기 거부를 확인했다. 오래된 `If-Match` 저장 요청은 `412`였고 디스크의 최신 파일은 보존됐다.
- 컨테이너를 재시작한 뒤 관리자 로그인과 저장한 문서·frontmatter 유지까지 확인했다. 테스트 컨테이너는 종료했다.

### 호스팅 적합성 결과

같은 Linux amd64 이미지로 두 개의 합성 Vault를 loopback에서 확인했다. 복원에는 별도 호스트 경로와 새 컨테이너를 사용했다.

| 검증 | 결과 |
| --- | --- |
| Obsidian 링크·첨부 | 중첩 한글 경로의 링크 해석과 동명 노트 후보가 맞았다. 원본 PNG·PDF는 다운로드한 바이트와 같았다. PNG 업로드·다운로드가 일치했고 조회 단계의 원본 SHA-256은 유지됐다. |
| 외부 편집 후 저장 | 파일 시스템에서 수정한 내용을 검색할 수 있었다. 이후 이전 `If-Match`로 저장하면 `412`와 최신 본문을 반환했고 디스크의 외부 수정본을 보존했다. |
| **동시 저장** | 첫 검사 12쌍 중 2쌍에서 같은 `If-Match`와 `last_modified`로 보낸 두 요청이 모두 `200`이었다. 관리자와 편집자를 분리한 후속 검사 24쌍 중 3쌍에서 한 요청이 `500`이었고, 그중 2쌍은 실패로 응답한 요청의 본문이 최종 파일에 남았다. |
| 권한과 WebSocket | 미인증 업그레이드를 `401`로 거부했다. 열람자는 공유 Vault의 파일 변경 이벤트를 받았다. 미공유 계정은 자신에게 공유된 별도 Vault의 이벤트를 받았고 비공개 Vault 이벤트는 받지 않았다. 비공개 첨부 GET 권한도 확인했다. |
| 별도 경로 복원 | 서비스를 중지한 뒤 Vault와 SQLite를 별도 경로로 복원했다. 파일 9개의 SHA-256, 합성 Git HEAD, 계정별 권한이 일치했고 기존 Tantivy 인덱스 없이 한글 검색을 다시 수행할 수 있었다. |

Librarium의 파일 수정 경로는 `If-Match` 검사와 실제 쓰기를 분리하며 수정 파일에는 직접 `fs::write`를 호출한다. 응답이 성공·실패를 정확히 나타내고 동시 편집의 두 작업을 보존한다는 기준을 충족하지 못했다. 현 버전은 사설 쓰기 호스팅에 배치하지 않는다. [Librarium 저장 처리](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/crates/librarium-server/src/routes/files.rs#L504-L564) · [파일 쓰기](https://github.com/cyrex562/librarium/blob/f230bc11f11979d8fde0c24e570d53dcd830f853/crates/librarium-core/src/file_service.rs#L223-L285)

React의 후보 REST 계약은 로그인·갱신, Vault 목록·트리, 검색, 본문과 `frontmatter` 분리 조회, 첨부 조회까지 확인했다. 쓰기에는 기존 Axum의 `base_hash`와 `409`를 기준으로 한다. 기존 Axum의 파일 수정 계약 테스트 6개가 통과했고, 같은 `base_hash`를 보낸 두 요청에는 `200`과 `409`가 각각 하나였다. 사설 요청 경로의 인증과 직접 파일 편집이 겹치는 경우는 별도 검증이 필요하다. [Axum 동시 저장 계약](../backend/tests/file_update_contract.rs)

### SilverBullet 3.0.1 격리 검증

공식 Linux amd64 이미지 `ghcr.io/silverbulletmd/silverbullet:3.0.1-slim`의 digest는 `sha256:111e1501cbe7b9c362b14c9ffb3ea1e8d5c32924dc9d46a127b4d790336c3ad0`이다. 이미지의 revision과 `/.instance` 응답에서 커밋 `1a4e3ad61b2ae696cdb33790a7282b5a30a5e63d`를 확인했다. 브라우저 런타임이 빠진 slim 이미지를 사용했고 MCP를 끈 상태에서 계정형 서버를 초기화했다. 임시 루트와 로컬 주소만 연결했고 테스트 후 컨테이너를 종료했다. [공식 릴리스](https://github.com/silverbulletmd/silverbullet/releases/tag/3.0.1) · [Docker 설정](https://docs.silverbullet.md/Administration/Server/Docker)

| 검증 | 결과 |
| --- | --- |
| 동시 저장 | 관리자와 편집자가 같은 SHA-256 `If-Match`로 저장한 48쌍에서 모두 `200` 하나와 `412` 하나를 반환했다. 매번 성공 응답을 받은 본문이 디스크에 남았다. |
| 외부 편집·병합 | 외부에서 수정한 뒤 이전 ETag로 보낸 저장을 `412`로 거부했고 외부 변경을 보존했다. 3방향 병합은 다른 줄의 두 수정을 합쳤고 같은 줄의 충돌에는 양쪽 내용을 남겼다. |
| 사설 Vault 권한 | 미인증 목록·본문·저장·첨부·검색 접근은 `401`, 권한 없는 계정의 문서·검색 접근은 `403`이었다. 열람자는 읽을 수 있고 저장은 거부됐다. 로그인 쿠키와 계정 API 토큰을 확인했다. |
| 한글 자료·복원 | 한글 경로 및 Markdown·frontmatter·wikilink 원문과 PNG 바이트가 일치했다. 검색 API에서 외부 수정한 한글 본문을 찾았다. 서버를 멈춘 뒤 별도 경로로 복원해 표본 파일 4개의 SHA-256과 열람 계정 권한을 확인했다. |

파일 API는 `GET /.fs`, `GET/PUT /.fs/*`, 검색 API는 `POST /.search/query`를 사용한다. 권한이 있는 사용자의 `If-Match` 없는 PUT도 허용됐다. React와 AI의 저장 경로는 기존 파일의 SHA-256 ETag를 `If-Match`로 보내고, `412`에서 최신 본문과 로컬 초안을 보존하는 동작을 검증한다. 파일 시스템 직접 편집과 HTTP 요청이 동시에 실행되는 상황, 실제 브라우저, 인덱스를 제외한 복원은 미검증이다. [HTTP API](https://docs.silverbullet.md/Integrations/HTTP%20API)

### 로컬 HTTPS 프록시 검증

이전 검증과 같은 SilverBullet 이미지에 `nginx:1.28-alpine`을 사용했다. Nginx 이미지 digest는 `sha256:a8b39bd9cf0f83869a2162827a0caf6137ddf759d50a171451b335cecc87d236`이다. 프록시의 HTTPS 포트만 루프백에 게시했다. SilverBullet은 프록시와 같은 네트워크 네임스페이스의 루프백에서만 읽을 수 있었다. 임시 CA와 `knowledgeos-poc.test`를 사용했으며 테스트 클라이언트에서만 루프백에 매핑했다.

| 검증 | 결과 |
| --- | --- |
| TLS·접속 경로 | 인증서의 호스트명과 임시 CA 검증이 통과했다. CA를 지정하지 않은 클라이언트는 인증서를 거부했다. SilverBullet의 기본 URL을 HTTPS 주소로 지정했고 `/.fs` 목록 요청은 프록시에서 리다이렉트 없이 전달됐다. |
| 인증·권한 | 로그인 쿠키의 `Secure`, `HttpOnly`, `SameSite=Lax`를 확인했다. 미인증 요청은 `401`, 쓰기 권한이 없는 요청은 `403`이었다. 동일 origin의 쿠키 세션 저장은 성공했고 다른 origin의 쿠키 세션 저장은 `403`이었다. |
| 조건부 저장 | `/.fs/*`에서 조건 없는 PUT·DELETE와 와일드카드 `If-Match`를 `428`로 막는 구성을 검증했다. 신규 생성은 `If-None-Match: *`로 허용했고 이미 있는 파일을 다시 생성하면 `412`였다. 같은 버전의 HTTPS 동시 저장 48쌍 모두 `200` 하나와 `412` 하나였으며 성공 응답의 내용이 디스크에 남았다. |
| 검색·복원 | 수정된 한글 문서를 검색했고, 정지 백업을 별도 경로로 복원한 뒤 같은 HTTPS 주소에서 파일 SHA-256 3개와 열람자 권한을 확인했다. |

위 검증은 임시 프록시와 HTTP 테스트 클라이언트에서 수행했다. 조건부 저장 규칙은 표에서 검증한 파일 PUT·DELETE 경로에 적용했다. k3s PoC 배포본은 클라이언트 dry-run과 격리 HTTPS 검증에 사용한 뒤 제품 계획에서 제외했다. [SilverBullet HTTP API](https://docs.silverbullet.md/Integrations/HTTP%20API) · [Nginx 프록시](https://nginx.org/en/docs/http/ngx_http_proxy_module.html)

## Phase 0 완료 조건

- 조회·검색·재시작 단계에서 원본 Markdown과 첨부의 경로 및 해시가 일치한다. 한글 검색·링크·첨부가 동작하고 편집 충돌 시 양쪽 작업을 복구할 수 있다.
- 미인증·권한 밖 브라우저와 실시간 변경 채널에 Vault 데이터가 전달되지 않는다. 허용된 계정은 역할에 따라 읽거나 편집할 수 있다.
- 별도 경로로 복원한 Vault와 권한 상태가 기준과 일치하고 필요 인덱스를 다시 만들 수 있다.
- 단일 Axum 서버의 실제 응답으로 브라우저의 Markdown 파일 생성·읽기·수정 권한과 디스크에 저장한 내용을 검증한다.

## 후속 Ink 검증 기준

- 합성 Ink Object를 Axum에 저장하고 권한이 있는 계정의 웹 화면에서 읽는다. Galaxy 앱 단계에서 기기 게시와 오프라인 복구를 연결한다.
- Ink 게시 응답이 유실되어 같은 요청을 재전송해도 저장 revision이 중복되지 않으며, PostgreSQL과 원본 파일을 격리 복원한 뒤 같은 노트와 revision을 읽을 수 있다.
