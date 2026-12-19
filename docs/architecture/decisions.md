# Decision Record (ADR)

- 상태: Active
- 최종 갱신: 2026-12-19

## ADR-001: Markdown 파일을 Source of Truth로 둔다

상태: ADR-008로 대체됨

### 결정

`knowledge/` 아래의 Markdown 파일을 유일한 원본으로 둔다.

### 이유

- AI Agent가 가장 적은 토큰으로 읽고 쓸 수 있다.
- VS Code, CLI, Git, 검색 도구와 자연스럽게 호환된다.
- 특정 노트앱 DB에 종속되지 않고 백업·복구가 단순하다.

### 단점 및 대안

- 파일 이동/삭제/충돌 처리와 모바일 UX를 직접 설계해야 한다.
- 대안: DB 중심 노트앱(Joplin/Many Notes), Git 중심 동기화(GitJournal), WebDAV 편집 조합.

## ADR-002: DB는 캐시로만 사용한다

상태: 검색 인덱스 원칙으로 범위 축소. Vault identity·키·Object revision·동기화 영속 상태는 ADR-008, ADR-011 및 ADR-012를 따른다.

### 결정

SQLite FTS5 검색 인덱스는 재생성 가능한 캐시로만 사용한다. `rm index.sqlite` 후 재구축해도 앱 검색이 정상 동작해야 한다.

## ADR-003: Git은 version history와 감사 로그로 사용한다

### 결정

Git은 필수 동기화 계층이 아니라 version snapshot, diff, rollback 도구로 사용한다. 장치 장애 복구는 별도 disk, NAS 또는 server의 bare repository 복제와 선택적 encrypted offsite backup으로 담당한다. application repository와 사용자 Vault repository는 분리한다.

- 개인 server MVP는 별도 Git service 없이 bare repository를 사용한다.
- Forgejo/Gitea는 다중 사용자·웹 diff·권한 관리 요구가 생길 때만 도입한다.
- 상세 정책은 [Vault·경로·백업 정책](../specs/vault-and-backup-policy.md#git-버전-관리와-백업-정책)을 따른다.

## ADR-004: MVP는 직접 구현을 우선 검토한다

### 결정

Many Notes와 Flatnotes를 직접 합치거나 포크하는 대신 참고 구현으로 분석하고 직접 구현한다.

### 이유

- Many Notes는 UI가 좋지만 DB 중심이라 filesystem-first 원칙과 충돌한다.
- Flatnotes는 파일 중심이지만 flat folder 철학이라 계층형 트리 요구와 충돌한다.

## ADR-005: Backend는 Python과 FastAPI를 사용한다

상태: ADR-006으로 대체됨 (PoC 검토 후 Rust/Axum으로 전환)

## ADR-006: Core Backend는 Rust와 Axum을 사용한다

### 결정

- core backend는 Rust 2024 edition과 Axum, Tokio, Serde, `tracing`(JSON 로그)을 사용한다.
- `unsafe` code는 project lint로 금지하고 `cargo fmt --check`, `cargo test`, `cargo clippy -- -D warnings`, `--locked`를 필수 품질 gate로 사용한다.
- Python AI runtime, PydanticAI, MCP는 core backend dependency에 포함하지 않는다.

### 이유

- KnowledgeOS backend의 주 책임은 안전한 filesystem 작업(경로 검증, atomic write, watcher, hash, SQLite, 동시성 제어)이며 단일 binary와 낮은 메모리 사용량이 self-hosted 운영에 유리하다.

## ADR-007: MVP는 단일 활성 Vault를 사용한다

### 결정

- process 하나당 하나의 활성 Vault만 사용한다(`KNOWLEDGEOS_KNOWLEDGE_ROOT` 변경 후 재시작).
- 설정된 root symlink는 startup에서 한 번 canonicalize한다.
- Vault 내부 descendant symlink는 대상 위치와 관계없이 모두 거부한다.
- 상세 계약은 [Vault·경로·백업 정책](../specs/vault-and-backup-policy.md#vault-경계-및-심볼릭링크-정책)을 따른다.

## ADR-008: Portable Knowledge Object Bundle을 원본 단위로 추가한다

상태: Accepted

### 결정

- KnowledgeOS의 핵심 단위를 Markdown 파일에서 Knowledge Object로 점진 확장한다. 기존 Markdown 파일은 계속 지원하며 자동 변환하지 않는다.
- 새 multimodal object의 영속 원본은 작은 object bundle(`object.json`)과 immutable content-addressed blob store(`blobs/sha256/...`)로 구성한다.
- `ObjectId`와 `ArtifactId`는 UUIDv7, `BlobId`는 `sha256:<hex>`로 식별하며 path는 locator로만 사용한다.
- transcript, summary, OCR, embedding, keyframe과 SQLite 검색 인덱스는 재생성 가능한 파생 데이터다. 사용자가 채택·수정한 결과만 durable blob과 immutable provenance record로 승격한다.
- blob을 먼저 publish하고 manifest를 나중에 publish한다. remote AI 전송은 governed adapter 경계를 거친다.

### 이유

- 음성·필기·이미지 원본은 AI 설명만으로 대체할 수 없고, path를 identity로 사용하면 rename·offline creation·lazy sync를 안정적으로 표현하기 어렵다.
- 상세 계약은 [Object 저장 계약](../specs/object-storage.md)을 따른다.

## ADR-009: Secure RAG와 Governed Retrieval을 기본 AI 접근 경계로 사용한다

상태: Accepted for next implementation phase

### 결정

- RAG는 평문 filesystem 직접 공유가 아니라 `Governed Retrieval Broker`를 통해 수행한다.
- Portable Vault에서는 local trusted Agent의 direct filesystem 접근을 호환성 경계로 유지한다.
- Secure Vault에서는 원본·manifest·민감 metadata를 암호화 보호하고, 인증된 broker가 필요한 context만 선택적으로 복호화한다.
- remote AI와 remote embedding은 artifact별 policy와 사용자 승인을 통과한 최소 context만 받는다.
- 민감정보 발견 시 원본 자동 삭제·수정은 금지하고 sanitized projection과 review queue를 별도로 생성한다.
- 상세 contract는 [Secure RAG](../specs/secure-rag.md)를 따른다.

## ADR-010: Ink를 원본 evidence로 보존하고 native Android capture로 수집한다

상태: Accepted

### 결정

- Android capture는 Kotlin·Compose·Jetpack Ink 1.0.0 stable API 기반 native 앱으로 구현하고, React PWA는 탐색·검색·Markdown 편집·Ink 미리보기·AI 검토를 담당한다.
- 장기 원본은 Android runtime serialization 자체가 아니라 KnowledgeOS가 versioning하는 fixed-point micrometre(`um`) 좌표 기반 Ink v1 JSON document다.
- 원본 stroke와 선택적 audio는 immutable blob으로 보존하고 render, OCR, diagram graph와 미채택 AI 결과는 재생성 가능한 derived data로 취급한다.
- `EvidenceLocation`에 원본 `ArtifactId`와 document coordinate를 가진 spatial region(`ArtifactRegion`)을 추가한다.
- AI가 만든 ADR·작업 목록은 사용자가 채택하기 전까지 proposal이며 승인 없는 repository write를 허용하지 않는다.
- 상세 계약은 [Object 저장 계약](../specs/object-storage.md#ink-knowledge-object-계약)과 [제품 설계](../product/vision.md#삼성-노트-대체-완료-기준)를 따른다.

## ADR-011: 단일 Axum 백엔드와 PostgreSQL을 사용한다

상태: Accepted (2026-12-10, 구현 및 격리 복구 검증 완료)

### 결정

- 기존 KnowledgeOS Rust/Axum 백엔드 하나에서 Markdown API와 Ink·Voice Object API를 모두 제공한다.
- 중앙 서버는 PostgreSQL을 노트 revision, 권한과 기기 동기화에 필요한 상태를 관리하는 제품 DB로 사용한다. 원본 파일 보존은 [ADR-008](#adr-008-portable-knowledge-object-bundle을-원본-단위로-추가한다)을 따른다.
- 웹 프론트엔드는 Vue 3에서 순수 React/TypeScript PWA로 일원화한다(2026-12-19 Vue 잔여 코드·테스트·의존성 제거 완료).

### 외부 호스팅 후보 검증 요약 (Librarium · SilverBullet)

자체 구현 대신 외부 오픈소스 서버 채택 여부를 2026-12 격리 PoC로 검증했으나 다음 이유로 제품 배포 대상에서 제외했다.

- **Librarium**: 합성 Vault의 한글 링크·첨부·권한은 동작했으나, 동시 저장 충돌 검증에서 이중 `200` 응답 및 `500` 실패 수정이 최종 파일에 남는 데이터 무결성 문제를 확인해 부적합으로 판정했다.
- **SilverBullet**: 2026-08-15 운영 환경에서 퇴역 완료(공유 원본 `/data/AppData/obsidian`은 무손실 보존). 3.0.1 격리 검증 결과 기존 KnowledgeOS의 권한·Object·충돌 경계를 대체하기보다 단일 Axum + PostgreSQL로 통합하는 편이 운영·보안 경계가 단순하다고 결론지었다.
- **Baalda 등 기타 후보**: 요구하는 filesystem-first + multimodal Object + 계정 폴더 권한 계약에 맞지 않아 제외했다.

상세 저장·복구 계약은 [Object 저장 계약](../specs/object-storage.md)에 기록한다.

## ADR-012: Local-first 및 공통 데스크톱 구조

상태: Proposed (2026-12-18, 설계 기준 · 구현 및 검증 진행 중)

### 결정안

- ADR-006·ADR-011의 단일 Rust/Axum 코드베이스를 공유한다. 중앙 서버와 데스크톱 로컬 코어는 각각 자신이 관리하는 Vault를 연다.
- macOS 앱의 Rust·egui UI를 Windows·Linux까지 지원하는 공통 데스크톱으로 발전시킨다. 로컬 실행과 인증은 OS 사용자에게 한정한다.
- 중앙 서버는 PostgreSQL로 확정 revision·권한·동기화 로그를 관리한다. 로컬 데스크톱은 SQLite 영속 상태(`SqliteObjectStorage` 포함) 및 원본 파일을 보관하고 Git은 백업·이력 수단으로 활용한다.
- 연결이 끊겨도 로컬 저장 commit과 검색이 가능해야 한다. 재연결 시 snapshot/cursor, base revision과 operation 멱등 처리로 변경을 교환하고 충돌본을 보존한다.
- Portable Vault를 먼저 적용한다. Secure Vault 복제는 별도의 key·권한 계약을 검증한 뒤 도입한다.

### 이유와 검증

- 공통 Axum 실행을 선택하면 기존 UI·API·도메인 정책을 그대로 재사용할 수 있다.
- ADR-002의 재생성 가능한 DB 원칙은 검색 projection에 한정하며, Local-first의 미전송 작업·journal·cursor·권한 및 서버 확정 상태는 백업 대상이다.
- 상세 설계는 [아키텍처](overview.md), [데이터 모델과 동기화 계약](data-and-sync.md), [로드맵](../product/roadmap.md)을 따른다.
