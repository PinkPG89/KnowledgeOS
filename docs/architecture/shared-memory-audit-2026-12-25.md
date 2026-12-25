# KnowledgeOS 공유 기억 아키텍처 감사

2026-12-25 · 기준 커밋 `f95767f60bd47b14cc6b29e3d9bd6ebb195e56e7` · 로컬 작업 트리

**판정 PARTIAL.** 사람이 작성한 지식과 에이전트가 명시적으로 남긴 작업 기억을 함께 보존하고 다른 클라이언트에서 이어 쓰는 기반은 동작한다. 특히 두 계정 간 이관과 오래된 수정 거부를 재현했다. 다만 **공유할 문서를 고르는 기준과 그 문서를 현재도 믿어도 되는지 판단하는 기준**은 대부분 작성자와 소비자의 규약에 맡겨져 있다. 자동으로 장기 기억을 채택하는 용도에는 아직 부족하다.

우선 적용할 범위는 합성 또는 저민감 프로젝트의 명시적 인계다. 에이전트별 계정과 프로젝트별 최소 권한을 설정하고, 경로를 알고 있으면 직접 조회하며, 기록의 커밋과 검증 결과를 다시 확인한다. 승인된 운영 절차를 에이전트가 자유롭게 갱신할 수 있는 인계 폴더와 함께 두지 않는 편이 안전하다.

## 1. 현재 아키텍처와 판정 범위

[설계 개요](overview.md)는 개인용 지식창고를 출발점으로 삼는다. [ADR-007~012](decisions.md#adr-007-mvp는-단일-활성-vault를-사용한다)는 단일 활성 Vault, Object 원본, Governed Retrieval, 단일 Rust/Axum 코어와 Local-first 방향을 설명한다. [개발 가이드](../guides/development.md#codex와-antigravity의-프로젝트-인계)는 공용 인계를 명시한다. 개요의 ‘설계 단계’ 문구보다 일부 동기화 구현이 앞서 있고, ADR-009의 AI 접근 경계는 현재 MCP보다 앞서 있다.

- IMPLEMENTED는 해당 범위의 구현을 확인했다는 뜻이다. 실행 근거는 별도로 표시한다. PARTIAL은 일부 경로나 보장만 충족한다.
- DESIGNED는 설계 근거만 있고, MISSING은 요구한 동작의 코드나 구체적 계약을 조사 범위에서 찾지 못했다는 뜻이다. UNVERIFIED는 실행 환경이나 측정 근거가 부족하다. NOT_REQUIRED는 목표 책임 밖이다.
- 경로는 저장소 루트 기준이며 아래에서 `src/`와 `tests/`는 각각 `backend/src/`와 `backend/tests/`다. 행 번호는 감사 시점 기준이다. 기존 미커밋 변경인 `.gitignore`, `TODO.md`를 유지했다. TODO의 완료 표시는 동작 증거로 사용하지 않았다.
- 실서버, 운영 DB, 실제 Vault와 각 하네스의 개인 세션은 조사 대상에서 제외했다. 아래 다이어그램은 소프트웨어 연결 경로를 나타낸다. 점선은 선택적 접근 또는 미검증 클라이언트 연결이다.

```mermaid
flowchart LR
  H["사용자 · 웹"] --> R["Axum REST"]
  A["Codex"] -.-> M["HTTP MCP /mcp"]
  B["Antigravity"] -.-> M
  L["로컬 프로세스"] --> T["stdio · local-stdio"]
  R --> P["WebAccess · role/root"]
  M --> P
  T --> P
  P --> W["Markdown 읽기 · IndexedMarkdownWriter"]
  P --> S["search_scoped"]
  W --> V["Portable Vault · Markdown"]
  W -->|저장 후 갱신| I["SQLite FTS5"]
  S --> I
  V -->|reconcile| I
  R --> O["Object API · manifest / blob"]
  D["Desktop · LocalCore · 로컬 Vault / outbox"] <-->|동기화| Y["/api/sync/v1"]
  Y <--> V
  Y --> Q["SyncStore · SQLite"]
  Y <--> O
  F["로컬 편집기"] -.-> V
  G["별도 Object 검색 경로"] --> K["GovernedRetrievalService · 정책과 ContextPack"]
```

마지막 연결은 [ObjectIndexRetrievalSource](../../backend/src/infrastructure/object_index_retrieval_source.rs#L56)가 구현한 RetrievalSource 인터페이스를 통한 결합 가능성을 나타낸다. 일반 MCP의 search/fetch에서 해당 서비스로 이어지는 런타임 호출은 확인되지 않았다. Herdr의 실제 배치도 이 저장소에서 확인되지 않았다.

## 2. 실제 데이터 흐름

| 작업 | 호출과 데이터 경계 | 근거 |
|---|---|---|
| 사람과 에이전트의 공동 편집 | REST와 MCP가 같은 AppState에서 Vault를 사용한다. 생성은 기존 경로를 보호하고 갱신은 base_hash를 비교한 뒤 임시 파일을 게시한다. | [AppState](../../backend/src/state.rs#L218), [REST](../../backend/src/api/files.rs#L90), [MarkdownWriter](../../backend/src/infrastructure/markdown_writer.rs#L167), [MCP](../../backend/src/mcp/tools.rs#L638) |
| 탐색과 상세 조회 | 계정 root와 질의 path_prefix를 검사하고 SQLite에서 제목·본문·태그를 검색한다. 결과에서 경로를 고르면 fetch가 파일 본문과 hash를 읽는다. 검색 결과와 읽은 시점은 다를 수 있다. | [search_root](../../backend/src/application/web_access/permissions.rs#L136), [SQL](../../backend/src/infrastructure/search_index.rs#L333), [tool_fetch](../../backend/src/mcp/tools.rs#L419) |
| 파생 색인 | 저장 후 갱신이 실패해도 파일 저장은 성공할 수 있다. 기동 시 원본과 재대조한다. 검색 초기화 실패 시 파일 API를 유지한다. | [sync_best_effort](../../backend/src/application/indexed_markdown_writer.rs#L56), [initialize_search_index](../../backend/src/state.rs#L275), [reconcile](../../backend/src/infrastructure/index_sync.rs#L114) |
| 로컬 편집과 서버 동기화 | 기존 cursor가 있으면 로컬 변경을 먼저 outbox에 기록하고 내려받기, 충돌 제외 후 전송, 다시 내려받기를 수행한다. 서버는 계정·기기·operation ID와 payload digest로 재시도를 판별한다. | [run_sync_cycle](../../apps/desktop/src/sync.rs#L181), [apply_operation](../../backend/src/infrastructure/sync_store/server.rs#L465), [base 검증](../../backend/src/infrastructure/sync_store/server_apply.rs#L229) |
| 복합 자료와 초안 | Object manifest에 revision·원본·파생물 정보를 둔다. REST 초안은 범위 내 검색과 Object 목록에서 인용을 구성하고 별도 accept로 저장한다. MCP 일반 쓰기에 이 승인 단계는 없다. | [manifest](../../backend/src/domain/knowledge_object/manifest.rs#L320), [create_grounded_draft](../../backend/src/api/ai_drafts.rs#L64), [accept_draft](../../backend/src/api/ai_drafts.rs#L155) |

중앙 동기화의 실제 상태 저장소는 [SyncStore](../../backend/src/state.rs#L254)와 [SQLite 테이블](../../backend/src/infrastructure/sync_store/schema.rs)이다. 계정용 PostgreSQL이나 Object용 어댑터가 있다는 사실만으로 중앙 sync log까지 PostgreSQL에서 동작한다고 볼 수 없다. 로컬에서 직접 파일을 수정하면 서버 권한 검사, 작업자 기록, 즉시 색인 갱신이 적용되지 않는다.

## 3. 목표 책임 분리와 상호운용성

| 요구사항 | 판정 | 확인 범위 |
|---|---|---|
| Codex와 Antigravity의 네이티브 하네스 유지 | IMPLEMENTED | 서버는 JSON-RPC 도구 요청을 받고 하네스 설치·세션 변환을 요구하지 않는다. [handler](../../backend/src/mcp/handler.rs#L33) |
| 실제 양쪽 하네스의 설정과 동시 접속 | UNVERIFIED | 예시 계정과 합성 요청으로 확인했다. 실클라이언트의 자동 발견, 인증과 재접속은 별도 검증 대상이다. |
| Herdr의 세션 유지 및 원격 접속 | UNVERIFIED | 이 저장소에서 실행·배치 증거를 찾지 못했다. KnowledgeOS 내부의 Herdr 어댑터는 NOT_REQUIRED다. |
| 오케스트레이션 분리 | IMPLEMENTED | [라우터](../../backend/src/api/mod.rs#L39)와 [도구 목록](../../backend/src/mcp/tools.rs#L31)에 에이전트 실행·배정·재시도 제어가 없다. 기기 동기화와 인계 기록은 데이터 작업이다. |
| LLM·IDE·특정 세션 포맷 독립성 | IMPLEMENTED | Markdown, REST, MCP 경로에 모델 호출이나 공급자 세션 ID가 필요하지 않다. local_session_handoff는 로컬 인증 전달용이다. |
| 동일 기억에 접근, 사용자·복수 에이전트 공동 관리 | IMPLEMENTED | 동일 Vault와 겹치는 권한 범위가 전제다. [서로 다른 계정의 인계 테스트](../../backend/tests/mcp_contract.rs#L749)가 통과했다. |
| MCP·REST·파일 접근 | IMPLEMENTED | HTTP MCP와 stdio, 파일 API, Portable Markdown을 확인했다. 각각의 권한 경계는 다르다. |
| 작업 상태와 컨텍스트 이관 | IMPLEMENTED | 사람이 읽을 수 있는 작업별 요약을 명시적으로 저장하고 인수한다. 자동 세션 복제는 NOT_REQUIRED다. |
| 교체 후 장기 보존 | PARTIAL | 저장한 노트는 계정과 독립적이다. 저장하지 않은 추론·진행 상태, 모든 과거 버전, 계정 폐기 후 이력 귀속은 보장되지 않는다. |
| 신규 에이전트 추가 | IMPLEMENTED | 기존 도구 계약 또는 REST를 따르는 클라이언트는 계정·허용 경로 설정으로 연결할 수 있다. 모든 외부 구현과의 호환성은 미검증이다. |

## 4. 기억 유형과 기능별 인터페이스

[MarkdownProjection](../../backend/src/domain/projection.rs#L7)은 제목, 본문, 태그, 링크, hash와 frontmatter JSON을 표현한다. [MarkdownProjectionParser](../../backend/src/infrastructure/markdown_projection.rs#L21)는 이를 추출한다. 임의 메타데이터를 보존할 수 있어도 검색 API가 모든 필드를 조건으로 받지는 않는다. 아래 판정은 **지식의 성격을 일관되게 구분하고 재사용하는 능력**을 기준으로 한다.

| 유형 | 판정 | 현재 사용 가능한 표현과 한계 |
|---|---|---|
| Semantic | IMPLEMENTED | 주제별 문서·태그·링크와 전문 검색으로 개념 및 프로젝트 지식을 관리할 수 있다. 벡터 검색은 필수 조건이 아니다. |
| Episodic | PARTIAL | 인계의 실행 결과와 장애 회고를 날짜별로 기록할 수 있다. 발생 시각·사건·해결 근거를 연결하는 공통 규약은 없다. sync change는 사건 설명을 대체하지 않는다. |
| Procedural | PARTIAL | 절차 노트와 저장소의 SKILL.md가 있다. 저장소 스킬이 자동으로 Vault에 등록되거나 승인된 절차만 검색되는 경로는 없다. |
| Decision | PARTIAL | ADR에 상태·이유·대안과 대체 관계의 선례가 있고 인계에 결정을 적는다. 저장소 ADR과 Vault는 별도이며 결정의 현재 유효성을 질의할 수 없다. |
| Working | PARTIAL | 작업 ID·브랜치·다음 단계·미확인 항목을 수동 갱신한다. 최신 상태 선택, 만료, 완료 처리 계약이 없다. |
| Handoff | IMPLEMENTED | [공유 스킬](../../.agents/skills/knowledgeos-handoff/SKILL.md)에서 필수 내용과 재조회·병합 절차를 정의하고 두 계정 왕복을 검증했다. 필드 강제는 없다. |

각 기억을 별도 DB나 디렉터리로 나누는 작업은 NOT_REQUIRED다. 현재 인계 규약은 작업별 파일을 사용하므로 새 범주도 선택적 메타데이터로 확장할 수 있다.

| 요구 기능 | 판정 | 대응 경로와 의미 |
|---|---|---|
| search_memory | IMPLEMENTED | MCP search, GET /api/search. 색인된 Markdown 대상이며 전체 Object 통합 검색은 미포함이다. |
| read_memory | IMPLEMENTED | fetch, GET /api/files/{path}. 원문·hash를 조회한다. |
| write_memory | IMPLEMENTED | create_note, POST /api/files. editor 권한이 필요하다. |
| update_memory | IMPLEMENTED | update_note, PUT /api/files/{path}. 최신 base_hash가 필요하며 충돌 시 재조회한다. |
| get_project_context | PARTIAL | list_tree → search(path_prefix, limit) → fetch 조합. 프로젝트의 현행 결정·작업·근거를 예산 내에서 선별하는 공통 계약은 없다. |
| record_decision | PARTIAL | 일반 노트로 근거를 저장할 수 있다. 결정 식별자, 대체 관계, 승인 상태의 검증은 없다. |
| create_handoff | IMPLEMENTED | 작업별 create_note 또는 기존 인계에 update_note. 전용 도구가 필요하지 않다. |
| read_handoff | IMPLEMENTED | 알려진 경로로 fetch하거나 작업 ID로 최대 5건 검색 후 선택한다. 최신본 자동 판별은 별도 문제다. |

근거는 [MCP dispatch](../../backend/src/mcp/tools.rs#L293), [REST 검색](../../backend/src/api/search.rs#L33), [파일 경로](../../backend/src/api/files.rs#L24), [생성 경로](../../backend/src/api/mod.rs#L53)와 [인계 테스트](../../backend/tests/mcp_contract.rs#L765)다.

## 5. Context Engineering

**전체 기억을 자동 주입하지 않는다.** MCP 클라이언트가 필요한 도구를 선택한다. 서버의 내부 파일 스캔, 전송하는 응답 크기, 최종 모델에 입력한 토큰은 구분해야 한다. 하네스가 반환값을 어떻게 주입하는지는 확인하지 않았다.

| 항목 | 판정 | 근거와 한계 |
|---|---|---|
| On-demand Retrieval 및 불필요한 주입 방지 | IMPLEMENTED | [tool_search](../../backend/src/mcp/tools.rs#L333)는 기본 20건, 최대 100건의 경로·제목·발췌·점수를 돌려준다. 인계 스킬은 최대 5건을 요청한다. fetch는 별도 호출이다. |
| 프로젝트별 컨텍스트 격리 | PARTIAL | root는 접근 제한이고 path_prefix는 검색 조건이다. 같은 root 아래 프로젝트는 자동 격리되지 않는다. 파일 접근은 OS 권한에 의존한다. |
| 메타데이터 필터 | PARTIAL | tags는 전문 검색에 포함되며 frontmatter_json은 보존된다. [SearchQuery](../../backend/src/domain/search.rs)에 유형·작성자·유효기간·검토 상태 조건은 없다. |
| 관련성 및 우선순위 | PARTIAL | [검색 SQL 348~361행](../../backend/src/infrastructure/search_index.rs#L348)은 root 없는 계정에 제목 5, 본문 1, 태그 2 가중치로 BM25를 적용한다. root가 있으면 점수 0과 경로순이다. 최신성·승인 우선순위도 없다. |
| 중복 방지 | PARTIAL | 같은 경로 생성, stale update, 동기화 재전송은 제어한다. 서로 다른 경로의 같은 결정, 유사 요약의 중복 채택은 제어하지 않는다. |
| 오래된 기억 관리 | MISSING | 일반 기억의 만료·대체·철회 상태와 기본 검색 제외 규칙이 없다. 파일 수정 시각이나 sync 이력 정리는 사실의 유효기간이 아니다. |
| 토큰 최적화 | PARTIAL | 발췌는 SQLite snippet의 24 토큰 단위이며 LLM 토큰과 다르다. fetch는 전체 본문을 준다. [응답 직렬화](../../backend/src/mcp/protocol.rs)는 text와 structuredContent에 같은 정보를 담는다. 실제 토큰 중복 여부는 클라이언트에 달렸다. |
| 출처 및 신뢰도 | PARTIAL | 경로·hash·수정 시각, 초안 인용과 Object evidence가 있다. 일반 노트의 인증된 작성자·근거 버전·검토자·신뢰 상태가 결합되지 않는다. |

### 직접 재현한 검색 차이

동일한 임시 Vault에서 `team/a.md`에는 제목 Other와 본문 kiwiprobe, `team/z.md`에는 제목과 본문 모두 kiwiprobe를 넣었다. 동일 빌드의 `mcp-stdio --role reader`에서 query=kiwiprobe, path_prefix=team으로 검색했다.

| 실행 조건 | 첫 결과 | 두 번째 결과 |
|---|---|---|
| root 미지정 | z.md · 1.87805e-6 | a.md · 1e-6 |
| --root team | a.md · 0 | z.md · 0 |

따라서 권장 설정인 프로젝트 제한 계정에서 상위 5건만 읽으면 관련도가 높은 문서가 빠질 수 있다. 권한을 완화하지 말고 범위 내 제목·태그 일치와 유효 상태를 우선 평가해야 한다. 범위 밖 문서의 변화가 점수에 영향을 주지 않는지도 검증한다.

## 6. 저장, 동기화, 장애 복구

| 항목 | 판정 | 검증과 잔여 위험 |
|---|---|---|
| 데이터 소유권 및 Markdown 이식성 | IMPLEMENTED | Portable Vault는 직접 열고 복사 가능한 파일이다. Object 원본·첨부, 권한·충돌 기록까지 보존하려면 추가 자료가 필요하다. |
| 로컬 ↔ 서버 | IMPLEMENTED | Markdown에 대한 서버·로컬 API 및 Desktop 클라이언트가 있다. [sync_contract](../../backend/tests/sync_contract.rs#L431)는 두 로컬 상태, 재시작, 충돌을 검사한다. |
| 기기별 전체 자료 동등성 | PARTIAL | 서버에는 첨부·Ink 테스트가 있다. [Desktop snapshot](../../apps/desktop/src/sync.rs#L257)은 markdown 본문만 받는다. [PWA](../../frontend/src/services/syncClient.ts) 및 [Galaxy 경로](../../apps/galaxy/app/src/main/kotlin/dev/pinkpg/knowledgeos/galaxy/sync/PortableVaultSyncEngine.kt)의 실제 기기 상호 운용은 미검증이다. |
| 복수 읽기·쓰기 | IMPLEMENTED | 같은 writer를 공유하는 서버 안에서 동일 base_hash의 동시 갱신은 하나만 성공한다. 여러 독립 프로세스나 외부 편집기가 같은 디렉터리를 직접 쓰는 경우는 UNVERIFIED다. [프로세스 내 잠금](../../backend/src/infrastructure/markdown_writer.rs#L195)만으로 그 범위까지 직렬화할 수 없다. |
| 충돌 감지와 해결 | IMPLEMENTED | 일반 편집은 충돌 거부 후 다시 읽고 병합한다. 동기화는 [충돌 보존 및 선택](../../backend/src/infrastructure/sync_store/client.rs#L406)을 지원한다. 자동 의미 병합은 없다. |
| 이력과 버전 | PARTIAL | revision, change seq, tombstone, receipt가 있다. [prune_history](../../backend/src/infrastructure/sync_store/server.rs#L552)로 정리 가능하다. 모든 파일 수정의 과거 본문과 작성자를 열람·복원하는 기능은 확인되지 않았다. |
| 백업과 복구 | DESIGNED | [백업 정책](../specs/vault-and-backup-policy.md#L77)과 [복구 세트](data-and-sync.md#L145)가 있다. 정책에 적힌 PostgreSQL과 별도로 현재 중앙 sync-state.sqlite도 복구 세트에 포함해야 한다. 일관된 백업을 자동 생성하고 별도 환경에 복원한 결과는 UNVERIFIED다. |
| 색인 정합성 | PARTIAL | 일반 저장 후 증분 갱신과 재대조는 동작한다. 직접 파일 수정 직후에는 이전 발췌가 남을 수 있다. |
| 장애 일관성 | PARTIAL | 파일 교체, DB 트랜잭션, 재시도 보호가 각각 있다. 파일과 DB를 함께 복구하는 보장은 부족하다. |
| Secure Vault 다기기 복제 | DESIGNED | [Secure RAG](../specs/secure-rag.md)와 [키 수명주기](../specs/key-lifecycle.md)의 제약이 있다. Portable 경로의 검증 결과를 적용할 수 없다. |

**직접 재현한 색인 지연.** 임시 Vault의 stdio 프로세스에서 oldprobe 검색 성공 후 외부에서 같은 파일을 newprobe로 교체했다. 직후 fetch는 새 본문을 반환했지만 search는 이전 발췌를 반환하고 새 단어에는 0건을 반환했다. 같은 state로 재기동하자 새 단어가 검색됐다. [기존 테스트](../../backend/tests/incremental_index_sync.rs#L83)도 명시적인 reconcile을 통한 복구를 검사한다. 삭제·정정이 중요한 정보는 발췌만으로 채택하지 않아야 한다.

**정적 검토에서 확인한 복구 위험 두 가지**는 실제 데이터 손실을 관찰했다는 뜻이 아니다.

1. [apply_snapshot_to_local](../../backend/src/infrastructure/sync_store/client.rs#L86)은 트랜잭션 시작 후 pending journal 삽입, 파일 교체, journal 완료, cursor 저장을 수행하고 마지막에 commit한다. [파일 교체](../../backend/src/infrastructure/sync_store/client_disk.rs#L253) 후 commit 전에 종료되면 파일만 바뀌고 pending 기록도 롤백될 수 있다. [설계의 선행 저널](data-and-sync.md#L78)과 차이가 있다. 서버도 dispatch_operation 후 receipt를 commit하므로 같은 장애 구간을 시험해야 한다.
2. [resnapshot_required](../../apps/desktop/src/sync.rs#L300)에서 [cursor만 초기화](../../backend/src/infrastructure/sync_store/client.rs#L521)하고 전체 사본을 다시 적용한다. outbox와 충돌 행은 유지되지만 snapshot은 일반 증분 적용과 달리 같은 경로의 미전송 편집을 대조하기 전에 파일을 쓴다. 최초 연결 시에도 기존 로컬 파일을 먼저 스캔하지 않는다. 로컬 본문과 outbox가 서로 다른 경우까지 보존되는지 검증이 필요하다.

## 7. Memory Governance와 보안

| 항목 | 판정 | 확인 범위 |
|---|---|---|
| 사용자 식별 | IMPLEMENTED | [HTTP MCP](../../backend/src/mcp/http.rs#L52)는 Origin과 Bearer를 검사한다. [인증](../../backend/src/state.rs#L153)은 hosted token 및 정적 계정 경로를 지원한다. |
| 개별 에이전트 식별 | PARTIAL | 계정 분리로 구별할 수 있다. [stdio](../../backend/src/main.rs#L91)는 local-stdio로 동작한다. 공유 자격증명으로 실제 작성 프로세스를 구별할 수 없다. |
| 프로젝트 접근 권한 | PARTIAL | root 기반 하위 경로 제한과 [계정·토큰 교집합](../../backend/src/application/web_access/permissions.rs#L151)이 있다. 독립 프로젝트 멤버십이나 파일 사본의 사후 회수는 보장하지 않는다. |
| 읽기·쓰기 분리 | IMPLEMENTED | reader 도구 목록 제한 및 직접 쓰기 거부를 [HTTP 계약](../../backend/tests/mcp_contract.rs#L215)으로 검사했다. editor는 이동·휴지통 작업도 가능하므로 인계 생성만 허용하는 권한보다 넓다. |
| 작성 주체·출처 | PARTIAL | sync는 계정·기기·작업을 구분한다. 일반 파일의 매 버전과 인증 주체를 영속적으로 연결하지 않는다. 직접 쓴 frontmatter의 작성자 표기는 자기 신고다. |
| 감사 로그 | PARTIAL | [MCP tracing](../../backend/src/mcp/handler.rs#L125)에 계정·역할·범위·도구·오류 여부·시간이 있다. 관리자 계정 감사와 문서별 이전/이후 hash, 결과, 주체를 연결한 변경 원장은 다르다. |
| 잘못된 기억 수정·무효화 | PARTIAL | 갱신·휴지통·복원은 지원한다. 근거를 남기면서 철회하고 후속 조회에서 제외하는 상태 전이는 없다. |
| 민감 정보 보호 | PARTIAL | [GovernedRetrievalService](../../backend/src/application/retrieval_service.rs#L174)에는 범위 재검사·중복 제거·마스킹·차단·승인 분기가 있다. 일반 MCP는 직접 FTS와 파일을 읽으므로 같은 정책을 보장하지 않는다. |
| Memory Poisoning 방지 | PARTIAL | 쓰기 범위 및 충돌 검사는 있다. 정상 editor가 거짓 정보를 쓰는 경우 검역·검토·승인된 버전 보호는 MISSING이다. |
| 문서 기반 간접 prompt injection 대응 | MISSING | 일반 MCP의 본문·발췌에 비신뢰 자료 표시나 지시문과 근거를 구별하는 응답 계약을 찾지 못했다. 외부 하네스 자체의 방어는 UNVERIFIED다. |
| 에이전트 기억을 기본적으로 불신 | PARTIAL | 인계 스킬은 브랜치·검증 결과 재확인을 요구하고 초안에는 accept가 있다. 직접 create_note/update_note로 쓴 내용은 즉시 일반 검색 대상이 될 수 있다. |

저장소는 자료의 출처·검토 상태를 전달하고 읽기 범위를 제한할 수 있다. 문서에 포함된 지시를 실행할지 판단하고 부작용이 큰 도구의 승인을 확인하는 책임은 각 하네스에 둔다. 검색 결과를 시스템 지시와 분리하고 외부 자료로 취급하는 권고는 [OWASP LLM01의 간접 주입 대응](https://genai.owasp.org/llmrisk/llm01-prompt-injection/)과 일치한다. 문자열 탐지 하나로 안전성을 보장할 수 없다.

## 8. 기술 품질, 구조적 부채와 검증 수준

| 품질 항목 | 판정 | 근거와 판단 |
|---|---|---|
| 모듈 응집도·저장/검색/동기화 분리 | PARTIAL | domain, application, infrastructure, api, mcp로 구분하고 쓰기를 공유한다. [REST 검색](../../backend/src/api/search.rs#L33)과 [MCP 검색](../../backend/src/mcp/tools.rs#L333)은 각각 검증·권한·색인 호출을 조합한다. 정책 추가 시 한 경로가 빠질 위험이 있다. |
| 모델·에이전트 독립성 | IMPLEMENTED | 노트 CRUD·FTS·동기화·인계에 추론 서버가 필요하지 않다. [초안](../../backend/src/api/ai_drafts.rs#L184)도 인용을 조립하는 함수다. |
| 확장성·유지보수성 | PARTIAL | 단일 코어 재사용과 선택적 저장 어댑터는 유리하다. [search_scoped](../../backend/src/infrastructure/search_index.rs#L308)는 lifecycle mutex를 잡은 채 질의한다. 동일 프로세스의 검색 병렬성에는 제약이 있다. 중앙 다중 writer 운영은 미검증이다. |
| CPU·메모리 효율 | UNVERIFIED | 기본 fetch의 [include_metadata](../../backend/src/mcp/tools.rs#L410)가 true여서 [backlink 계산](../../backend/src/infrastructure/links.rs#L42)이 범위 내 다른 노트를 읽는다. [디스크 스캔](../../backend/src/infrastructure/sync_store/client.rs#L158)은 본문을 BTreeMap에 모은다. 실제 부하는 측정하지 않았다. |
| 대규모 초기 동기화 | PARTIAL | Desktop이 한 응답의 Markdown 본문들을 모아 JSON으로 전송하며 [로컬 요청 제한](../../backend/src/api/sync_local.rs#L29)은 32 MiB다. 한 요청이 한도를 넘는 경우의 분할 처리를 확인하지 못했다. |
| 장시간 운영 안정성 | UNVERIFIED | 검색 장애 시 기능 축소, 재시작·재시도 테스트와 장기 가동, 디스크 고갈, 강제 종료 복구 검증은 범위가 다르다. |
| 테스트 범위 | PARTIAL | 아래 계약과 프로세스 테스트가 통과했다. 행·분기 커버리지, 실기기·운영 설정과 장시간 부하는 미측정이다. |
| 불필요한 추상화 | NOT_REQUIRED | 여섯 저장소, 별도 기억 서버, 벡터 DB, 중앙 에이전트 실행기는 현재 요구 달성에 필요하지 않다. 연결되지 않은 정책 구성 요소를 먼저 재사용한다. |

### 이번 실행에서 확인한 사항

- 백엔드 Rust 테스트 러너 집계 **328 passed, 0 failed, 0 ignored**. [hosted_accounts_contract.rs 631~634행](../../backend/tests/hosted_accounts_contract.rs#L631)은 테스트 DB URL이 없으면 즉시 반환한다. 이 1건을 실제 PostgreSQL 검증으로 세지 않았다. 운영 자격증명을 사용하지 않았다.
- MCP 계약 5건 모두 통과했다. HTTP 인증·Origin·메서드, reader 제한, editor 편집·이동·휴지통, 실제 stdio 바이너리, 별도 계정 인계를 포함한다. 인계 테스트의 두 주체는 테스트 클라이언트다.
- sync 계약 11건 모두 통과했다. 기기 폐기·범위, 멱등 처리, 오프라인 충돌·재시작, tombstone, 첨부, 링크 포함 이동, Ink, 해결 선택, 브리지 제한, 이력 정리와 재동기화 요구, PWA 인증을 다룬다.
- 추가로 [Desktop 3프로세스 테스트](../../apps/desktop/src/axum_integration.rs#L849) **1건 통과**. 중앙 서버와 두 LocalCore가 편집 충돌을 보존하고 로컬 버전을 선택한 뒤 같은 내용으로 수렴했다. Linux에서 별도 임시 디렉터리를 사용한 결과다. 실제 macOS·Windows 간 통신 시험은 아니다.
- 별도 stdio 실험 2건에서 제한 계정 정렬과 외부 파일 변경에 따른 검색 지연을 재현했다. 인덱스 복구 외의 장애 주입, 운영 복원, 웹·Galaxy 전체 테스트, Herdr, 실제 Codex↔Antigravity 왕복은 수행하지 않았다.

저장소 루트에서 재실행할 명령이다. backend 디렉터리에서 고정된 Rust toolchain을 사용한다.

```bash
cd backend
env -u KNOWLEDGEOS_TEST_ACCOUNTS_POSTGRES_URL cargo test --locked --offline -j 3 -- --test-threads=3
cargo test --manifest-path ../apps/desktop/Cargo.toml --locked --offline -j 2 standalone_desktop_two_way_sync_with_central_server_and_conflict_resolution -- --ignored
```

## 9. 개선 로드맵

우선순위는 잘못된 기억의 확산, 원본 훼손 가능성, 검색 품질 순으로 정했다. 아래는 제안이며 현재 구현 사항에 포함하지 않았다.

| 우선순위 | 범위와 변경 | 완료 판정 |
|---|---|---|
| P0 · 신뢰 경계 | 기존 WebAccess를 유지한다. 공유 인계 쓰기와 승인된 지식 변경을 분리한다. REST·MCP의 AI 소비 경로에서 본문·제목·발췌를 모두 비신뢰 자료로 전달한다. 기존 정책 엔진의 마스킹·차단·승인을 적용하고 목적지 분류를 클라이언트 자기 신고에만 맡기지 않는다. | 동일 자료의 search와 fetch에서 같은 정책이 적용된다. editor가 자신을 승인자로 기록해도 승인되지 않는다. 폐기한 계정은 다시 읽을 수 없고 테스트 문서의 지시가 하네스 권한을 바꾸지 않는다. |
| P0 · 원본 보호 | 최초 연결·재스냅샷 시 로컬 파일과 미전송 사본을 대조한다. 내구성 있는 선행 journal을 확정하고 재시작 시 hash로 완료·복구·격리를 판단한다. 동일 Vault의 쓰기는 가능한 한 한 코어로 모은다. | 기존 로컬 파일이 있는 첫 연결, 미전송 편집과 서버 변경이 겹친 재동기화, 파일 교체 전후 강제 종료를 각각 시험해 양쪽 내용과 작업 ID를 복구한다. |
| P0 · 복구 검증 | 원본과 Object·첨부, 계정·권한, sync 상태, 키 복구용 메타데이터의 일관된 복구 세트를 별도 환경에 복원한다. 색인은 재생성한다. | 대표 원본 hash, 권한, 미전송 변경, 오래된 기기의 재접속과 색인 결과를 대조하고 복구 시점과 소요 시간을 기록한다. |
| P1 · 기억 계약과 변경 이력 | 선택적 frontmatter와 기존 projection을 확장한다. 인증된 주체·시각·문서 ID·전후 hash·근거·승인자를 서버 변경 기록에 남긴다. 외부 파일 수정은 출처 미확인으로 처리한다. | 기존 노트를 일괄 변환하지 않아도 열 수 있다. 이동 후에도 연결이 유지되고 승인 후 본문이 바뀌면 재검토된다. 철회한 결정은 기본 결과에서 제외된다. |
| P1 · 검색과 정합성 | REST와 MCP가 같은 조회 함수를 사용하도록 한다. 범위 제한 후 프로젝트 내부 순위, 유형·상태·날짜 필터, 중복 제거, 발췌 예산을 적용한다. 색인 실패를 재시도하고 중요한 발췌의 hash를 확인한다. | 앞의 두 재현 사례를 회귀 테스트로 만든다. 권한 밖 자료가 순위에 영향을 주지 않고 수정 후 오래된 발췌가 채택되지 않는다. |
| P1 · 실제 이관 | 별도 제한 계정으로 실제 두 하네스를 연결하고 새 세션과 대체 클라이언트로 인수한다. Herdr의 재접속 시험을 기억 검증과 분리한다. | 작성 → 재접속 → 검색 → 갱신 → stale 거부 → 계정 교체 후 재열람을 확인한다. 이전 대화 파일 없이 작업을 이어갈 수 있다. |
| P2 · 규모 검증 | 문서 수와 동시 사용자 수를 늘려 검색·fetch·동기화 지연, RSS, CPU, 응답량과 하네스 입력 토큰을 측정한다. 병목에 따라 backlink 색인, 분할 전송, 증분 스캔을 도입한다. | 한국어 질의의 상위 5건 적중률과 지연 분포, 색인 지연, 장시간 메모리 추세를 기준선과 비교한다. |

**기존 구조 안에서 가능한 변경**은 태그·frontmatter, 인계 규약, 공통 조회 함수, 제한 범위 정렬, 선택적 발췌와 색인 재시도다. **저장 계약을 재설계할 부분**은 파일·DB 간 장애 복구 순서와 인증 주체가 결합된 변경·승인 이력이다. 파일을 직접 편집할 자유와 모든 쓰기의 인증 강제를 동시에 보장하기 어렵다. Portable 편집을 허용하되 서버가 확인한 버전에만 승인 상태를 부여하는 방식이 이식성을 유지한다.

## 10. 개선 후 목표 아키텍처

```mermaid
flowchart TB
  U["사용자"] --> H["Herdr · 터미널 유지 및 원격 접근"]
  H --> C["Codex 네이티브 하네스"]
  H --> A["Antigravity 네이티브 하네스"]
  U --> W["웹 · 로컬 앱"]
  C --> E["MCP / REST"]
  A --> E
  N["추가 에이전트"] --> E
  W --> E
  subgraph Core["KnowledgeOS · 단일 Rust/Axum 코어"]
    E --> P["인증 · 프로젝트 범위 · 역할"]
    P --> R["공통 조회 · 정책 · 근거 · 예산"]
    P --> D["기록 · OCC · 검토와 무효화"]
    R --> I["재생성 가능 검색 색인"]
    R --> V["Markdown · Object · 첨부"]
    D --> J["선행 journal · 변경 및 승인 이력"]
    J --> V
    V --> I
    Y["기기 동기화 · 충돌 보존"] --> D
  end
  L["로컬 Vault · outbox"] <--> Y
  F["외부 Markdown 편집"] --> L
  V --> B["일관된 복구 세트"]
  J --> B
```

제안하는 최소 메타데이터는 선택적 `kind`, `project`, `task_id`, `source_refs`, `supersedes`, `valid_until`이다. 프로젝트 표기는 검색에만 사용하며 실제 권한은 서버가 판정한다. 기존 sync entity ID를 재사용할 수 있는지 먼저 확인한다. 식별 정보가 없는 파일도 검색할 수 있게 유지한다. 신뢰도는 임의의 수치보다 확인 가능한 근거와 해당 버전의 검토 상태로 표현한다.

인계는 미검토 상태에서도 허용된 작업자가 찾을 수 있어야 한다. 반면 승인된 절차나 결정만 필요한 조회에서는 검토된 현행 버전을 우선한다. 첫 단계에서는 기존 search와 fetch의 선택적 인자만 확장해도 된다. 묶음 조회가 반복될 때 프로젝트 컨텍스트 API를 추가한다. 작업 배정과 모델 선택, 세션 복원, 도구 실행 승인은 하네스와 사용자에게 남긴다.

## 11. 최종 평가

KnowledgeOS는 **명시적으로 기록한 기억을 에이전트 교체 후에도 읽고 수정할 수 있는 공용 기반**으로 설계됐고 핵심 흐름이 동작한다. 개별 에이전트의 개인 기억을 자동 수집하거나 원본 세션을 복제할 필요는 없다. 지금의 한계는 어떤 버전을 믿고 사용할지, 어떤 범위에서 무엇을 먼저 보여줄지, 장애 후 어떤 상태로 복원할지를 일관되게 보장하지 못하는 데 있다.

단일 Rust 코어, Portable Markdown과 Object 원본, 파생 색인, 해시 기반 충돌 제어, 독립 클라이언트를 유지한다. 우선 기존 경로에 검토·출처와 복구 보장을 연결하고, 실클라이언트 이관과 복원 시험을 통과한 범위부터 공용 장기 기억으로 확대하는 것이 타당하다.
