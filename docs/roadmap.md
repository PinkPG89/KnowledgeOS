# Roadmap

- 상태: Knowledge Object 전환 active roadmap + legacy baseline
- 최종 갱신: 2026-12-11

제품은 단일 Rust/Axum 백엔드와 PostgreSQL을 사용한다. **웹 Markdown 작성·저장 → 서버와 웹의 Object·AI 기능 → Galaxy 앱** 순서로 개발한다. React 화면에서 Axum을 통한 Markdown 저장을 검증했다. [제품 구현 순서](product-redesign.md#구현-순서) · [현재 작업](../TODO.md)

## 2026-07-28 방향 전환

아래 Markdown 중심 phase와 완료 내역은 삭제하지 않고 구현 이력으로 보존한다. 신규 개발의
active roadmap은 다음 문서를 따른다.

1. [Knowledge Object 전환 분석](knowledge-object-transition-analysis.md)
2. [Voice Knowledge Object 최소 수직 프로토타입](voice-knowledge-object-prototype-plan.md)
3. [Ink Knowledge Object 최소 수직 프로토타입](ink-knowledge-object-prototype-plan.md)
4. [Knowledge Object 점진 전환 계획](knowledge-object-migration-plan.md)
5. [ADR-008](decision-record.md#adr-008-portable-knowledge-object-bundle을-원본-단위로-추가한다)
6. [ADR-010](decision-record.md#adr-010-ink를-원본-evidence로-보존하고-native-android-capture로-수집한다)

Phase 1의 object identity, immutable blob, atomic manifest와 governed retrieval 기반은
구현되어 있다. Phase 2A `I00`의 JSON Schema, Rust strict parser와 fixture는 완료했다.
Galaxy 단계의 첫 Ink 구현 단위인 Kotlin encoder와 Rust decoder의 fixture 검증을 마쳤다.
다음은 Galaxy 실기기에서 S펜으로 한 장을 작성하고 오프라인 상태에서 복구하는 검증이다.
[삼성 노트 대체 기준](product-redesign.md#삼성-노트-대체-완료-기준)을 적용한다. Voice Object 계약은 취소하지 않고
Ink의 optional audio, timed evidence와 processing 기반으로 재사용한다. 웹 Markdown의 현재 작업 범위는 [TODO](../TODO.md)를 따른다.

## 시각화

- [KnowledgeOS 좌→우 구현 로드맵](knowledgeos-roadmap.drawio)
- Draw.io 또는 [diagrams.net](https://app.diagrams.net/)에서 열어 편집합니다.

## Phase 0: 조사와 기준 확정

- [x] Many Notes UI 구조 분석
- [x] Flatnotes filesystem 저장 방식 분석
- [x] 참고 구현 commit과 license 기준 고정
- [x] 채택·제외 항목 문서화
- [x] 작은 구현 단위와 완료 기준 정의
- CodeMirror 6 모바일 편집 UX 검증
- Rust/Axum 파일 API PoC 진행 중
- [x] Rust/Axum backend skeleton과 health contract test
- [x] Canonical path policy와 Rust value object
- [x] 단일 활성 Vault와 symlink containment policy
- [x] UTF-8 Markdown read API와 SHA-256 snapshot
- [x] Exclusive Markdown create API
- [x] Atomic update와 base hash conflict detection
- [x] Docker backend build와 Vault bind mount smoke 구성
- [x] Lazy Tree API와 depth-1 stable listing
- [x] Vue 3 installable PWA foundation과 offline shell
- [x] Desktop 3영역과 mobile drawer responsive shell
- [x] Lazy tree frontend state model과 API boundary validation
- [x] Keyboard와 touch를 지원하는 lazy file tree UI
- [x] Markdown deep link, read-only open flow와 mobile drawer 연동
- [x] KnowledgeOS 핵심 아키텍처 확정
- [x] 디렉터리 구조 확정
- API 초안과 구현 상태 동기화
- Frontend 기술과 컴포넌트 경계 ADR 확정

완료 기준:

- 포크할지, 새로 만들지 결정
- Markdown 파일 원본 원칙 확정
- MVP API 확정
- 구현 전에 문서가 Source of Truth 역할을 수행

상세 문서:

- [Reference Implementation Analysis](reference-implementation-analysis.md)
- [Incremental Implementation Plan](incremental-implementation-plan.md)
- [Git Versioning and Backup Policy](git-backup.md)

## Phase 1: MVP

- [x] 설치 가능한 PWA foundation
- [x] 모바일 responsive app shell
- [x] 파일 트리 backend API
- [x] 파일 트리 frontend UI
- [x] Markdown 파일 deep link와 읽기
- [x] 새 Markdown 문서 추가 UI
- Markdown editor
- 파일 읽기/저장
- 파일 생성/삭제/이름변경
- [x] 검색 API와 반응형 검색 UI
- Git 수동 version snapshot

완료 기준:

- iPhone/Galaxy에서 30분 이상 실제 작성 가능
- PC에서는 VS Code로 같은 `knowledge/` 편집 가능
- AI가 파일 직접 수정 후 UI에서 반영 가능

## Phase 2: 안정화

- filesystem watcher
- index rebuild
- optimistic concurrency
- `_trash/` 복구
- 자동 Git version snapshot과 별도 repository 복제
- 인증/권한
- Docker Compose

완료 기준:

- 외부 파일 수정, 삭제, 이동 후 인덱스 복구 가능
- AI 대량 수정 후 `git diff`로 검토 가능
- 서버 재시작 후 데이터 일관성 유지

## Phase 3: Knowledge 기능

- Wiki link
- Backlink
- tag index
- related notes
- duplicate detection
- note template
- daily note

완료 기준:

- Obsidian의 핵심 지식관리 흐름 일부 대체 가능
- DB를 지워도 모든 기능 재구성 가능

## Phase 4: Optional Remote Access

- 원격 AI용 제한 접근 adapter
- 사용자가 명시적으로 선택한 ChatGPT 대화의 구조화된 Markdown capture
- directory allowlist와 인증
- 변경 audit log
- 선택적 MCP gateway
- remote change review

완료 기준:

- local AI는 filesystem 직접 접근을 유지
- 모든 ChatGPT 대화를 자동 수집하거나 ChatGPT history를 대체하지 않음
- 원격 adapter를 제거해도 Markdown workspace가 완전함
- MCP는 실제 client 요구가 확인된 경우에만 도입
