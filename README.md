# KnowledgeOS

KnowledgeOS는 **삼성 노트 수준의 필기 완성도를 목표로 사람이 AI와 함께 쓰는 개인용 Self-hosted 지식창고**다. Galaxy에서 기록하고 웹에서 다시 찾아 편집한다. AI는 권한 안에서 Markdown·필기·음성의 원본을 인용해 정리하고, 채택한 결과는 다시 검색할 수 있는 지식으로 축적한다. Markdown과 Knowledge Object의 원본은 파일로 보존하고 검색 인덱스는 다시 만들 수 있게 설계한다.

기본 개발 언어는 **Rust**다. 재설계는 **Rust/Axum 애플리케이션 백엔드 하나, PostgreSQL, React/TypeScript 브라우저 UI**를 기준으로 한다. 같은 백엔드가 Markdown과 필기·음성 Object API를 제공한다. [호스팅 재설계](docs/hosting-redesign.md)

첫 구현 범위는 **웹에서 `.md` 파일을 생성·편집·저장하고 다시 여는 흐름**이다. 웹과 서버의 기본 기능을 갖춘 뒤 Knowledge Object 기능을 확장하고, Galaxy 앱은 마지막 단계에 개발한다. [현재 작업](TODO.md)

Apple Silicon Mac에는 별도 **Rust·egui 데스크톱 앱**을 제공한다. 첫 화면에서 폴더를 탐색하고 Markdown 문서를 검색·열람할 수 있다. [Mac 앱 실행](docs/development.md#macos-데스크톱-앱)

| 문서 | 내용 |
| --- | --- |
| [제품 재설계](docs/product-redesign.md) | 삼성 노트 수준의 품질 목표, Galaxy·웹·AI 사용 흐름과 검증 기준 |
| [TODO](TODO.md) | 현재 작업 순서와 완료 조건 |
| [개발 안내](docs/development.md) | 로컬 실행, 테스트, 검증 결과 기록 |
| [GitHub 호스팅 후보](docs/upstream.md) | 파일 기반 서버, 동기화, 공개 도구 비교 |
| [호스팅 재설계안](docs/hosting-redesign.md) | 서버 경계, 대안, PoC와 전환 기준 |
| [미확인 항목](docs/unknown.md) | 채택 전에 검증할 질문과 판정 기준 |
| [아키텍처](docs/architecture.md) · [의사결정 기록](docs/decision-record.md) | 현재 설계와 기존 ADR |
| [로드맵](docs/roadmap.md) · [구현 계획](docs/incremental-implementation-plan.md) | Knowledge Object 전환, Markdown 구현 이력과 작업 식별자 |
| [API](docs/api.md) · [Frontend](docs/frontend-components.md) · [데이터 모델](docs/data-model.md) | 인터페이스, UI와 저장 형식 |
| [디렉터리 구조](docs/directory-structure.md) · [경로 정책](docs/path-policy.md) · [Vault 정책](docs/vault-policy.md) · [백업](docs/git-backup.md) | 저장소 탐색과 데이터 관리 |
| [Secure RAG](docs/secure-rag-architecture-decision.md) · [Object 전환 계획](docs/knowledge-object-migration-plan.md) | 원본 접근 경계와 호환성 |

단일 백엔드의 첫 검증에는 합성 Vault를 사용한다. 운영 Vault 연결과 인증·접속 경로 변경은 별도 승인 후 진행한다.
