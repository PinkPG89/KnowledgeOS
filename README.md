# KnowledgeOS

KnowledgeOS는 Obsidian의 Markdown 작업과 삼성 노트 수준의 S펜 필기를 하나의 개인용 Self-hosted 지식창고에서 이어가는 프로젝트다. Markdown과 Knowledge Object의 원본을 파일로 보존하고 AI는 허용된 자료를 검색·인용해 사용자가 채택할 결과를 제안한다.

**제품 목표는 Local-first다.** Mac·Windows·Linux 데스크톱과 Galaxy에서 내려받은 지식을 연결 없이 열고 작성·검색하며, 중앙 서버와 연결되면 확정 revision 및 변경을 동기화한다. 독립형 데스크톱 Vault는 서버 가입 없이 사용할 수 있도록 설계한다.

기본 개발 언어는 **Rust**다. 기존 Rust/Axum 애플리케이션 백엔드의 domain·application 정책을 중앙 서버와 로컬 데스크톱 코어에서 공유한다. 중앙 상태는 PostgreSQL, 데스크톱 로컬 상태는 SQLite를 사용한다. 데스크톱은 Rust·egui, 웹은 React/TypeScript PWA, Galaxy는 Kotlin·Compose·Jetpack Ink를 사용한다.

현재 React 웹의 Markdown·Object·AI 흐름, macOS의 로컬 Axum Markdown 작업, Galaxy의 단일 페이지 필기·오프라인 저장 및 멱등 게시가 구현되어 있다. 공통 데스크톱 패키징, Windows 실기기, 양방향 Local-first 동기화와 웹 오프라인 자료 보관은 다음 구현 범위다. [구현·검증 현황](TODO.md)

## 문서 안내

| 문서 | 담당 내용 |
| --- | --- |
| [제품 설계](docs/product-redesign.md) | 플랫폼별 사용자 경험, 오프라인 요구와 제품 품질 기준 |
| [아키텍처](docs/architecture.md) | Local-first 구성, 중앙/로컬 실행, 공통 데스크톱, OS·권한 경계 |
| [데이터 모델과 동기화 계약](docs/data-model.md) | 원본, identity, revision, journal, snapshot/cursor, 충돌·복구 |
| [로드맵](docs/roadmap.md) · [TODO](TODO.md) | 구현 단계·통과 조건 및 실제 진행 상황 |
| [개발 안내](docs/development.md) · [개발 인수인계](docs/development-handoff.md) · [Docker](docs/docker.md) | 현재 코드 진입점, 실행 방법, 검증 이력과 후속 Agent 작업 |
| [API](docs/api.md) · [Object 저장 계약](docs/object-storage-contract.md) · [Frontend](docs/frontend-components.md) | 기존 구현 인터페이스와 상세 계약 |
| [경로 정책](docs/path-policy.md) · [Vault 정책](docs/vault-policy.md) · [디렉터리 구조](docs/directory-structure.md) · [백업](docs/git-backup.md) | 플랫폼 간 파일·권한·보존 기준 |
| [Secure RAG](docs/secure-rag-architecture-decision.md) · [키 수명주기](docs/secure-key-lifecycle-plan.md) | 보호 원본·AI 접근과 로컬 보안 |
| [Obsidian 전환](docs/obsidian-vault-migration-plan.md) · [Ink](docs/ink-knowledge-object-prototype-plan.md) · [Voice](docs/voice-knowledge-object-prototype-plan.md) | 이전 및 유형별 구현 계약 |
| [결정 기록](docs/decision-record.md) · [미확인 항목](docs/unknown.md) | 아키텍처 선택 근거와 검증할 문제 |
| [호스팅 조사 이력](docs/hosting-redesign.md) · [upstream](docs/upstream.md) · [점진 구현 계획](docs/incremental-implementation-plan.md) · [Object 전환](docs/knowledge-object-migration-plan.md) | 기존 후보, 검증 이력, 과거 작업 ID·상세 계획 |

초기 `a10-*`, `b01-*` ~ `b09-*`, `c01-*` ~ `c05-*` 및 안정화 단계 문서와 [초기 Draw.io 로드맵](docs/knowledgeos-roadmap.drawio)은 기존 구현의 세부 검증 기록이다. 현재 개발 우선순위와 Local-first 계약은 위의 아키텍처·데이터 모델·로드맵을 기준으로 확인한다.

개발·복구 검증에는 합성 Vault 또는 허가된 사본을 사용한다. 운영 Vault 전환, 인증·접속 경로 변경은 별도 승인 범위에서 진행한다.
