# Decision Record

- 상태: Active
- 최종 갱신: 2026-12-18

## ADR-001: Markdown 파일을 Source of Truth로 둔다

상태: ADR-008로 대체됨

### 결정

`knowledge/` 아래의 Markdown 파일을 유일한 원본으로 둔다.

### 이유

- AI Agent가 가장 적은 토큰으로 읽고 쓸 수 있다.
- VS Code, CLI, Git, 검색 도구와 자연스럽게 호환된다.
- 특정 노트앱 DB에 종속되지 않는다.
- 백업과 복구가 단순하다.

### 단점

- DB 중심 앱보다 고급 기능 구현이 느릴 수 있다.
- 파일 이동/삭제/충돌 처리를 직접 설계해야 한다.
- 모바일 UX는 별도 구현이 필요하다.

### 대안

- Joplin/Many Notes처럼 DB를 원본으로 사용
- GitJournal처럼 Git을 동기화 중심으로 사용
- WebDAV 기반 파일 편집 앱 조합

## ADR-002: DB는 캐시로만 사용한다

상태: 검색 인덱스 원칙으로 범위 축소. Vault identity·키·Object revision·동기화 영속 상태는 ADR-008, ADR-011 및 ADR-012를 따른다.

### 결정

SQLite나 검색 엔진은 재생성 가능한 캐시로만 사용한다.

### 이유

AI가 파일을 직접 수정해도 앱 상태가 복구 가능해야 한다.

### 단점

인덱스 재생성 비용이 발생한다.

### 운영 기준

`rm cache.db && rebuild-index` 후에도 앱이 정상 동작해야 한다.

## ADR-003: Git은 version history와 감사 로그로 사용한다

### 결정

Git은 필수 동기화 계층이 아니라 version snapshot, diff, rollback 도구로 사용한다. 장치 장애 복구는 별도 disk, NAS 또는 server의 repository 복제와 선택적 offsite backup으로 담당한다.

### 이유

모바일에서 Git UX는 좋지 않다. 다만 AI가 파일을 수정하는 환경에서는 변경 추적과 복구가 중요하다.

### 단점

실시간 동기화 문제는 Git이 해결하지 않는다.

같은 disk의 local commit은 disk 장애에 대한 backup이 아니다. application source repository와 사용자 Vault repository도 분리해야 한다.

### 운영 기준

- 개인 server MVP는 별도 Git service 없이 bare repository를 사용할 수 있다.
- Forgejo나 Gitea는 Web UI, 다중 사용자, 권한 관리가 필요할 때만 도입한다.
- 상세 정책은 [Git Versioning and Backup Policy](git-backup.md)를 따른다.

## ADR-004: MVP는 직접 구현을 우선 검토한다

### 결정

Many Notes와 Flatnotes를 직접 합치는 대신, 두 프로젝트를 참고 구현으로 분석한다.

### 이유

- Many Notes는 UI가 좋지만 DB 중심이다.
- Flatnotes는 파일 중심이지만 flat folder 철학이라 트리 구조 요구와 충돌한다.
- 두 프로젝트를 억지로 합치면 유지보수 비용이 커진다.

### 대안

- Flatnotes fork 후 tree 구조 추가
- Many Notes fork 후 filesystem-first로 대수술
- 완전 신규 구현

## ADR-005: Backend는 Python과 FastAPI를 사용한다

상태: ADR-006으로 대체됨

### 결정

- Python 최소 버전은 3.12로 한다.
- FastAPI와 Pydantic Settings를 사용한다.
- dependency와 lock file은 `uv`로 관리한다.
- package는 `src` layout으로 구성한다.
- pytest, Ruff, mypy를 필수 품질 도구로 사용한다.

### 선택 이유

- filesystem 처리와 AI, MCP, PydanticAI 계층을 같은 생태계에서 운영할 수 있다.
- Pydantic 모델을 API 입력 검증과 설정 검증에 함께 활용할 수 있다.
- `uv`는 개발 환경과 container build에서 동일 lock을 빠르게 재현할 수 있다.
- `src` layout은 설치되지 않은 로컬 package를 실수로 import하는 문제를 줄인다.

### 장점

- OpenAPI contract를 자동 생성할 수 있다.
- strict typing과 runtime validation을 함께 적용할 수 있다.
- AI 기능 추가 시 언어 경계를 만들지 않아도 된다.

### 단점

- CPU 집약 작업과 대규모 동시성에서는 Go 또는 Rust보다 불리할 수 있다.
- Python dependency와 type checker 설정을 지속적으로 관리해야 한다.

### 대안

- Go와 Chi 또는 Fiber로 filesystem API 구현
- TypeScript와 Fastify로 frontend와 언어 통일
- Django와 Django REST Framework 사용

### 운영 기준

- production과 CI는 `uv.lock`을 frozen mode로 설치한다.
- application log는 JSON 형식으로 표준 출력에 기록한다.
- 환경 설정은 `KNOWLEDGEOS_` prefix를 사용하고 secret을 repository에 저장하지 않는다.
- API process는 Markdown 원본과 index cache의 수명을 분리한다.

## ADR-006: Core Backend는 Rust와 Axum을 사용한다

### 결정

- core backend는 Rust 2024 edition과 Axum을 사용한다.
- async runtime은 Tokio, serialization은 Serde를 사용한다.
- application log는 `tracing`을 사용해 JSON으로 출력한다.
- `unsafe` code는 project lint로 금지한다.
- formatting, test, strict Clippy를 필수 품질 gate로 사용한다.
- Python AI runtime, PydanticAI, MCP는 core backend dependency에 포함하지 않는다.

### 선택 이유

- KnowledgeOS backend의 주 책임은 AI orchestration이 아니라 안전한 filesystem 작업이다.
- path 검증, atomic write, watcher, hash, SQLite, 동시성 제어는 Rust의 type과 ownership model에 적합하다.
- 외부 AI는 `knowledge/`를 직접 공유하므로 backend 내부 Python AI 생태계가 필수가 아니다.
- 단일 binary와 낮은 memory 사용량은 self-hosted 운영에 유리하다.

### 장점

- compile time에 type, lifetime, thread safety 문제를 조기에 발견한다.
- garbage collector 없이 예측 가능한 memory와 latency를 제공한다.
- runtime이 포함된 단일 binary로 배포할 수 있다.
- `Result` 기반 오류 처리를 통해 실패 경로를 명시한다.

### 단점

- Python 또는 Go보다 초기 개발 속도가 느릴 수 있다.
- ownership, lifetime, trait, async에 대한 학습 비용이 있다.
- compile time과 dependency build cache를 관리해야 한다.

### 대안

- Go: 개발 속도와 운영 효율의 균형이 좋지만 Rust보다 type과 memory safety 보장이 약하다.
- C#과 ASP.NET Core: 생산성과 framework 성숙도가 높지만 배포 runtime과 규모가 더 크다.
- Python과 FastAPI: PoC에는 빠르지만 core storage server의 장기 효율성과 compile-time 안전성이 낮다.

### 운영 기준

- CI와 release build는 `Cargo.lock`을 `--locked`로 검증한다.
- `cargo fmt --check`, `cargo test`, `cargo clippy -- -D warnings`를 통과해야 한다.
- panic에 의존하지 않고 운영 오류는 typed `Result`로 반환한다.
- local external AI 접근은 filesystem을 기본으로 하고 원격 adapter는 별도 component로 분리한다.
- 학습을 돕는 주석은 Rust 문법 설명보다 ownership, error boundary, architecture 선택 이유에 집중한다.

## ADR-007: MVP는 단일 활성 Vault를 사용한다

### 결정

- process 하나당 하나의 활성 Vault만 사용한다.
- `KNOWLEDGEOS_KNOWLEDGE_ROOT` 변경 후 재시작해 Vault를 바꾼다.
- 설정된 root symlink는 startup에서 한 번 해석한다.
- Vault 내부 descendant symlink는 대상 위치와 관계없이 모두 거부한다.

### 선택 이유

- 외부 AI와 UI가 동일한 Markdown directory를 명확한 경계로 공유해야 한다.
- watcher, index, Git backup을 하나의 canonical root에 연결하면 운영 상태가 단순해진다.
- root symlink만 허용하면 mount 유연성을 유지하면서 내부 path 정책을 일관되게 적용할 수 있다.

### 장점

- 잘못된 root 설정을 network bind 전에 발견한다.
- 모든 filesystem use case가 동일한 containment 정책을 공유한다.
- Vault 선택과 내부 symlink 허용 여부를 분리할 수 있다.

### 단점

- Vault 변경 시 process 재시작이 필요하다.
- 여러 Vault의 동시 검색과 실행 중 전환을 지원하지 않는다.
- 적대적 local process에 대한 TOCTOU 가능성은 별도 강화가 필요하다.

### 대안

- 실행 중 단일 Vault 전환
- 여러 Vault 동시 활성화
- root를 포함한 모든 symlink 거부
- containment를 만족하는 descendant symlink 허용

### 운영 기준

- startup에서 root 존재, directory 여부, canonical path, 열람 가능성을 검증한다.
- index와 watcher는 startup에서 고정한 canonical root만 사용한다.
- 고위험 다중 사용자 운영이 필요하면 `openat2` 또는 capability handle 방식을 도입한다.

## ADR-008: Portable Knowledge Object Bundle을 원본 단위로 추가한다

상태: Accepted for prototype

### 결정

- KnowledgeOS의 핵심 단위를 Markdown 파일에서 Knowledge Object로 점진 전환한다.
- 기존 저장소와 앱을 유지하고, 같은 코드베이스의 격리된 Voice Object 수직 기능으로
  가설을 검증한 뒤 코어를 교체한다.
- 새 multimodal object의 영속 원본은 작은 object bundle과 immutable content-addressed
  blob store로 구성한다.
- ObjectId는 논리적 지식, ArtifactId는 객체 내부의 역할·출처, BlobId는 실제 byte
  content를 식별하며 path는 locator로만 사용한다.
- transcript, summary, OCR, embedding, keyframe과 SQLite index는 재생성 가능한
  파생 데이터다.
- 자동 파생 결과는 state cache에 두고 사용자가 채택·수정한 결과만 durable blob과
  immutable provenance record로 승격한다.
- 기존 Markdown 파일은 계속 지원하며 자동으로 bundle로 변환하지 않는다.
- object identity는 path와 독립적인 UUIDv7이다.
- prototype에서는 하나의 original artifact를 하나의 object가 소유하되 동일 byte는 같은
  SHA-256 BlobId로 물리적 중복을 제거한다.
- remote AI에 원본을 전송하는 기능은 core storage와 분리된 governed adapter가
  담당하며 prototype 범위에서는 구현하지 않는다.

### 선택 이유

- 음성, 이미지와 영상은 AI 설명만으로 대체할 수 없는 원본 데이터다.
- path를 identity로 사용하면 rename, offline creation과 object 관계를 안정적으로
  표현할 수 없다.
- manifest가 없으면 artifact membership, 사용자 metadata와 생성 provenance를 DB 없이
  복구할 수 없다.
- object-local media는 단순하지만 영상, lazy sync와 동일 byte 재참조 시 대용량 복사와
  backup 결합을 만들기 때문에 metadata와 blob의 물리 수명을 분리해야 한다.
- 현재 filesystem safety, Markdown editor, tolerant parser, reconciliation과 PWA 기반은
  재사용 가치가 높다.
- 즉시 코어를 교체하면 검증되지 않은 제품 가설 때문에 현재 기능과 사용자 데이터를
  불필요하게 위험에 노출한다.

### 장점

- 원본 media를 보존해 더 좋은 모델로 derived artifact를 다시 만들 수 있다.
- DB를 삭제해도 object identity와 원본 관계를 복구할 수 있다.
- 기존 Markdown 호환성과 현재 UI 자산을 유지하면서 새 모델을 검증할 수 있다.
- object 단위 provenance, timed evidence와 AI 전송 정책을 명시할 수 있다.
- metadata-first sync와 original blob의 lazy transfer를 같은 identity model에서 지원할 수
  있다.
- 실패한 prototype을 격리해 legacy 기능으로 rollback할 수 있다.

### 단점

- 전환 기간에 legacy path identity와 ObjectId가 병존한다.
- manifest와 filesystem artifact 사이의 crash consistency를 직접 구현해야 한다.
- object와 legacy 검색 projection을 한동안 함께 운영해야 한다.
- browser offline media queue는 Markdown draft보다 storage와 복구가 복잡하다.
- bundle 내부 구조를 변경할 때 schema version과 migration policy가 필요하다.
- content-addressed blob의 orphan GC와 reference integrity 검증이 필요하다.
- object directory만 복사한 경우 media가 빠지므로 self-contained export assembler가
  필요하다.

### 대안

- 기존 Markdown에 attachment metadata만 추가: 초기 구현은 빠르지만 path identity와
  single-file 전제가 누적되어 제외한다.
- core를 즉시 전면 교체: 장기 구조는 단순하지만 현재 기능과 데이터 위험이 커 제외한다.
- 별도 저장소에 독립 prototype: 격리는 쉽지만 앱, 배포와 UI를 복제하고 통합 비용이
  커서 제외한다.
- DB를 Knowledge Object의 유일한 원본으로 사용: 관계 query는 쉽지만 local-first
  portability, direct filesystem access와 rebuild 원칙에 맞지 않아 제외한다.
- 모든 original/derived 파일을 object directory에 함께 저장: self-contained 복사와 사람이
  이해하기는 쉽지만 대용량 media 중복, metadata-first sync와 backup 계층 분리가 어려워
  runtime canonical layout에서는 제외하고 export 형식으로만 제공한다.

### 운영 기준

- `object.json`, 사용자 작성 파일, provenance와 original/accepted `blobs/**`를 backup
  대상으로 둔다.
- state root의 derived cache와 object/search SQLite는 삭제 후 rebuild할 수 있어야 한다.
- original artifact는 자동 처리기가 overwrite하거나 자동 삭제하지 않는다.
- blob을 먼저 publish하고 manifest를 나중에 publish한다. 중간 장애의 orphan blob은
  보존 기간과 reachability scan을 통과한 뒤에만 GC한다.
- browser capture payload는 OPFS, outbox metadata는 IndexedDB에 두고 offset 기반
  resumable upload를 사용한다.
- cloud transfer는 artifact별 정책, 승인과 audit가 준비되기 전에는 허용하지 않는다.
- prototype은 기존 Markdown API와 index를 변경하지 않는 별도 feature boundary와
  `object-index.sqlite`로 시작한다.
- 제품, 데이터 복구와 운영 gate를 통과한 뒤에만 object 중심 코어와 기본 UX로 전환한다.

### 재검토 조건

- Android PWA가 원본 capture를 안정적으로 보존하지 못함
- bundle scan만으로 identity와 provenance를 복구할 수 없음
- transcript evidence를 원본 시간 구간과 안정적으로 연결할 수 없음
- object 기능의 사용자 가치가 확인되지 않음
- object/legacy 병존 비용이 예상보다 커 안전한 점진 migration이 불가능함

상세 단계와 gate는
[Knowledge Object 점진 전환 계획](knowledge-object-migration-plan.md)을 따른다.

## ADR-009: Secure RAG와 Governed Retrieval을 기본 AI 접근 경계로 사용한다

상태: Accepted for next implementation phase

### 결정

- RAG는 평문 filesystem 직접 공유가 아니라 `Governed Retrieval Broker`를 통해 수행한다.
- Portable Vault에서는 local trusted Agent의 direct filesystem 접근을 호환성 경계로
  유지한다.
- Secure Vault에서는 원본·manifest·민감 metadata를 보호하고, 인증된 broker가 필요한
  context만 선택적으로 복호화한다.
- remote AI와 remote embedding은 artifact별 policy와 사용자 승인을 통과한 최소 context만
  받을 수 있다.
- `note.md`는 필수가 아니라 human-readable projection이며, structured transcript와 원본
  media는 별도 artifact로 보존한다.
- 민감정보 탐지는 저장 직후, 외부 전송 직전, 정기 정밀 검사에서 수행한다.
- 원본 자동 삭제·수정은 금지하고, sanitized projection과 review queue를 별도로 생성한다.

### 선택 이유

- ciphertext만으로는 의미 검색과 embedding을 수행할 수 없으므로 retrieval runtime에서
  권한 확인 후 선택적으로 복호화해야 한다.
- 전체 Vault를 AI에 보내지 않으면 비용, context noise와 개인정보 전송을 줄일 수 있다.
- 사용성은 Secure Inbox로 유지하고, 위험한 작업만 승인 흐름으로 제한할 수 있다.
- Portable 파일 호환성과 민감 데이터 보호를 하나의 저장 모드에 억지로 결합하지 않는다.

### 재검토 조건

- local protected index가 검색 품질 또는 복구성을 충족하지 못함
- unlock session과 key recovery를 운영할 수 없음
- 사용자가 approval queue를 지속적으로 처리하지 않음
- remote AI 전송 정책을 감사 가능한 형태로 보장할 수 없음

상세 contract는 [Secure RAG와 Knowledge Object 접근 경계](secure-rag-architecture-decision.md)를 따른다.

## ADR-010: Ink를 원본 evidence로 보존하고 native Android capture로 수집한다

상태: Accepted for prototype design

### 결정

- 첫 프로토타입은 architecture sketch를 근거 기반 검토·결정·실행으로 연결한다. 장기 필기
  품질과 일상 사용 기준은 [제품 재설계](product-redesign.md#품질-검증)를 따른다.
- Android capture는 Jetpack Ink stable API를 사용하는 native feature로 구현하고 기존 PWA는
  object 탐색, 검색, Markdown 편집과 AI review에 유지한다.
- 장기 원본은 Android runtime serialization 자체가 아니라 KnowledgeOS가 versioning하는
  fixed-point coordinate 기반 Ink document다.
- 원본 stroke와 선택적 audio는 immutable blob으로 보존하고 render, OCR, diagram graph와
  미채택 AI 결과는 재생성 가능한 derived data로 취급한다.
- `EvidenceLocation`에 원본 ArtifactId와 document coordinate를 가진 spatial region을 추가한다.
  audio time range는 별도 evidence로 유지하고 capture-session provenance로 연결한다.
- remote AI에는 whole canvas가 아니라 policy를 통과한 region render와 sanitized projection만
  전달한다.
- AI가 만든 ADR와 작업 목록은 사용자가 채택하기 전까지 proposal이며 승인 없는 repository
  write를 허용하지 않는다.

### 선택 이유

- Samsung Notes와 Goodnotes가 이미 필기, 검색, text 변환과 audio sync를 제공하므로 기능
  목록만으로는 차별화하기 어렵다.
- KnowledgeOS의 기존 object identity, immutable blob, governed retrieval과 provenance는
  원본 그림 영역을 실행 결과까지 연결하는 데 재사용할 수 있다.
- native capture는 stylus latency와 palm rejection 품질을 확보하고, application-owned source
  contract는 Samsung device나 하나의 Android library에 장기 데이터를 종속시키지 않는다.

### 장점

- 원본을 보존해 OCR·diagram·AI model을 다시 적용할 수 있다.
- AI 답변과 accepted artifact를 정확한 그림 영역과 음성 구간으로 역추적할 수 있다.
- Android capture와 desktop knowledge management의 책임이 분리된다.

### 단점

- native Android와 web frontend 두 client surface를 운영해야 한다.
- spatial evidence, original revision과 stale reference 처리가 추가된다.
- 초기 필기 기능 breadth는 전문 필기 앱보다 제한적이다.

### 대안

- PWA-only ink: code sharing은 유리하지만 production stylus UX 위험 때문에 제외한다.
- Samsung 전용 API: Galaxy 최적화에는 유리하지만 platform portability 때문에 제외한다.
- 필기 엔진 자체 개발: 핵심 제품 가설과 무관한 구현 비용 때문에 제외한다.

### 재검토 조건

- 실기기 capture 품질이나 offline 원본 보존이 완료 기준을 통과하지 못함
- region evidence가 원본 revision과 안정적으로 결합되지 않음
- 사용자가 근거 기반 architecture review보다 일반 필기 기능을 더 중요하게 평가함

상세 contract와 단계별 gate는
[Ink Knowledge Object 최소 수직 프로토타입](ink-knowledge-object-prototype-plan.md)을 따른다.

## ADR-011: 단일 Axum 백엔드와 PostgreSQL을 사용한다

- 상태: 채택 (2026-12-10), PostgreSQL Object 최초 게시·조회 구현 및 격리 복구 검증 완료
- 기존 KnowledgeOS 백엔드 하나에서 Markdown API와 Ink·Voice Object API를 제공한다. Baalda와 SilverBullet은 제품 배포 대상에서 제외한다.
- 중앙 서버의 PostgreSQL을 노트 revision, 권한과 기기 동기화에 필요한 상태를 관리하는 제품 DB로 채택한다. Markdown과 Knowledge Object의 원본 파일 보존은 [ADR-008](#adr-008-portable-knowledge-object-bundle을-원본-단위로-추가한다)을 따른다.
- Markdown과 Object의 인증·저장 경로를 한 서버에서 운영한다. PostgreSQL과 파일에 걸친 최초 게시·재시도·복구의 구현 계약은 [Object 저장 계약](object-storage-contract.md)에 기록한다. 범용 동기화 목표는 ADR-012를 따른다.

## ADR-012: Local-first 및 공통 데스크톱 구조

상태: Proposed (2026-12-18, 설계 기준 · 구현 및 검증 대기)

### 결정안

- ADR-006·ADR-011의 단일 Rust/Axum 코드베이스를 공유한다. 중앙 서버와 데스크톱 로컬 코어는 각각 자신이 관리하는 Vault를 연다.
- macOS 앱의 Rust·egui UI를 Windows·Linux까지 지원하는 공통 데스크톱으로 발전시킨다. 로컬 실행과 인증은 OS 사용자에게 한정한다.
- 중앙 서버는 PostgreSQL로 확정 revision·권한·동기화 로그를 관리한다. 로컬 데스크톱은 SQLite 영속 상태 및 원본 파일을 보관하고 Git은 백업·이력 수단으로 활용한다.
- 연결이 끊겨도 로컬 저장 commit과 검색이 가능해야 한다. 재연결 시 snapshot/cursor, base revision과 operation 멱등 처리로 변경을 교환하고 충돌본을 보존한다.
- Portable Vault를 먼저 적용한다. Secure Vault 복제는 별도의 key·권한 계약을 검증한 뒤 도입한다.

### 이유와 대안

기존 중앙 API에 초안만 보존하는 접근은 작성 중 연결이 끊겼을 때의 일부 내용 복구에 유리하다. 독립형으로 작업하려면 파일·검색·원본 저장 서비스가 기기에 존재해야 한다. 공통 Axum 실행을 선택하면 현재 UI와 API·도메인 정책을 활용할 수 있다. UI에 Rust 라이브러리를 직접 결합하는 방법보다 기존 호출 경계를 유지하지만 프로세스 수명주기와 안전한 IPC가 추가된다.

Git 기반 복제와 직접 공유 폴더는 파일의 이력·복사에 사용할 수 있다. 사용자 scope, Object revision, pending operation, stale 삭제와 이동 묶음에 대한 제품 수준의 충돌 처리는 별도 계약이 필요하다.

### 검증과 영향

- [아키텍처와 대안](architecture.md) · [데이터 모델 및 동기화](data-model.md) · [로드맵](roadmap.md)
- ADR-002의 재생성 가능한 DB 원칙은 검색 projection에 적용한다. Local-first의 미전송 작업·journal·cursor·권한 및 서버의 확정 상태는 백업 대상이다.
- 첫 검증은 macOS·Windows·Linux의 독립 실행과 Portable 각 기기 간 변경 충돌·복구다.
