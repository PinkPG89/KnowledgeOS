# KnowledgeOS

KnowledgeOS는 Obsidian의 Markdown 작업과 삼성 노트 수준의 S펜 필기를 하나의 개인용 Self-hosted 지식창고에서 이어가는 프로젝트다. Markdown과 Knowledge Object의 원본을 파일로 보존하고 AI는 허용된 자료를 검색·인용해 사용자가 채택할 결과를 제안한다.

**제품 목표는 Local-first다.** Mac·Windows·Linux 데스크톱과 Galaxy에서 내려받은 지식을 연결 없이 열고 작성·검색하며, 중앙 서버와 연결되면 확정 revision 및 변경을 동기화한다. 독립형 데스크톱 Vault는 서버 가입 없이 사용할 수 있도록 설계한다.

기본 개발 언어는 **Rust**다. 단일 Rust/Axum 애플리케이션 백엔드의 domain·application 정책을 중앙 서버와 로컬 데스크톱 코어에서 공유한다. 중앙 계정·Object 상태는 PostgreSQL, 데스크톱 로컬 상태는 SQLite를 사용한다. 데스크톱은 Rust·egui, 웹은 React/TypeScript PWA, Galaxy는 Kotlin·Compose·Jetpack Ink를 사용한다.

현재 단일 Rust/Axum 코어(내장 MCP Streamable HTTP/`stdio`, 호스팅 계정·관리자 API, `/api/sync/v1/*` 양방향 동기화), React PWA(선택 오프라인 보관·동기화·Markdown/Object/AI/Vault 정리), 공통 데스크톱 앱(독립 실행 내장 백엔드·macOS/Windows/Linux·실시간 분할 보기·양방향 동기화), Galaxy 앱(다중 페이지 S펜 필기·올가미 선택/이동/삭제·PDF 원본 보존 주석 합성·오프라인 다중 노트 동기화)이 구현 및 자동 테스트되어 있다. 실기기(macOS Retina/IME, Windows GUI, Galaxy S펜, iOS Safari) 최종 확인과 운영 배포 전환은 별도 승인 절차로 진행한다. [구현·검증 현황](TODO.md)

## 문서 안내

문서는 성격별로 `docs/` 아래 5개 디렉터리에 정리되어 있다.

| 분류 | 문서 | 담당 내용 |
| --- | --- | --- |
| **제품·계획** | [제품 설계](docs/product/vision.md) · [로드맵](docs/product/roadmap.md) · [TODO](TODO.md) | 플랫폼별 UX·오프라인 요구·대체 기준, 단계별 목표·교차 검증 표, 실제 진행 현황 |
| **디자인** | [데스크톱 UI 기준](apps/desktop/DESIGN.md) · [macOS 독립 시안](docs/design/macos-desktop-mockup.html) | macOS 네이티브 품질 다크 UI 시안(토큰 편집 가능) 및 공통 데스크톱 UX 기준 |
| **아키텍처** | [아키텍처](docs/architecture/overview.md) · [데이터·동기화](docs/architecture/data-and-sync.md) · [결정 기록 (ADR)](docs/architecture/decisions.md) | Local-first 구성, 디렉터리 구조, 식별자·revision·충돌·복구, 아키텍처 결정 근거 |
| **계약·정책** | [API 명세](docs/specs/api.md) · [Object 저장](docs/specs/object-storage.md) · [Vault·경로·백업](docs/specs/vault-and-backup-policy.md) | HTTP/MCP 인터페이스, PostgreSQL/SQLite/Ink/Voice 저장 계약, 경로·심볼릭링크·Git 백업 규칙 |
| **보안** | [Secure RAG](docs/specs/secure-rag.md) · [키 수명주기](docs/specs/key-lifecycle.md) | Governed Retrieval, 민감정보 정책, OS 키 저장소·Native IPC·SQLite v5 키 수명주기 |
| **가이드** | [개발·운영 가이드](docs/guides/development.md) · [Obsidian 전환](docs/guides/obsidian-migration.md) · [k3s 배포](deploy/k3s/README.md) | 로컬·macOS·Galaxy·Docker 빌드/검증 절차, Obsidian Vault 전환 및 k3s 배포·복구 절차 |

개발·복구 검증에는 합성 Vault 또는 허가된 사본을 사용한다. 운영 Vault 전환, 인증·접속 경로 변경은 별도 승인 범위에서 진행한다.
