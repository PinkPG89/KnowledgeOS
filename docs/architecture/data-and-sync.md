# 데이터 모델과 Local-first 동기화 계약

- 상태: Markdown·Object·첨부·링크 묶음 양방향 동기화 구현 완료(`sync-state.sqlite`, `/api/sync/v1/*`, Desktop·Galaxy·PWA 오프라인 클라이언트, 로컬 제어 API 루프백 격리, PWA 쿠키+기기ID 인증 및 Galaxy Keystore 토큰 암호화); 다중 노드용 중앙 PostgreSQL 동기화 어댑터는 5단계 운영 확장 범위
- 갱신: 2026-12-23
- 기준: [아키텍처](overview.md), [Object 저장 계약](../specs/object-storage.md), [API 명세](../specs/api.md)

## 원본과 영속 상태

Markdown은 경로, UTF-8 원문 및 첨부 파일을 보존한다. YAML frontmatter는 선택 사항이며 기존 파일을 import할 때 강제 ID나 새 frontmatter를 삽입하지 않는다. Knowledge Object는 manifest, 사용자 artifact와 immutable blob의 묶음으로 보존한다. 검색, OCR, 전사 및 미리보기는 원본 또는 사용자 채택 artifact에서 다시 만들 수 있는 파생 데이터다. 계정 권한, Vault identity, 키 metadata, 기기 동기화 상태와 미전송 작업은 영속 상태다.

| 유형 | 현재 | 동기화 목표 |
| --- | --- | --- |
| Markdown | canonical path, SHA-256 `hash`, `base_hash` 비교 저장 | path와 독립된 UUIDv7 문서 ID, 확정 revision, 원본 hash |
| 첨부 | 원본 path와 바이트 SHA-256 | 독립 ID, path, content hash와 size, revision, 문서 참조 |
| Ink·Voice Object | `ObjectId`, manifest revision, SHA-256 blob | 기존 ID·artifact·manifest 계약 사용. 로컬 working version과 확정 revision 상태를 연결 |
| 폴더 | canonical path | 안정적인 ID, parent/path 상태. 빈 폴더와 이동·삭제 유지 |
| 인덱스 | SQLite FTS5/Object projection | 데이터 복원 후 재생성 |
| 동기화 작업 | Ink 최초 게시의 `Idempotency-Key` | 모든 동기화 mutation에 고유 operation ID, base와 결과, 처리 receipt |

Markdown의 예시 형식은 기존과 같다.

```markdown
---
title: KnowledgeOS Architecture
tags:
  - architecture
---

# KnowledgeOS Architecture

본문과 [[연결된 노트]], [상대 링크](./다른 노트.md)를 보존한다.
```

문서 제목·태그는 원문에서 읽고, 이동 시 원문의 상대 링크와 wiki link는 기존 Vault 정리 기능으로 갱신한다. 동명 wiki link는 후보를 보여주고 선택한다. [Vault·경로·백업 정책](../specs/vault-and-backup-policy.md)을 모든 복제·가져오기·이동 작업에 적용한다.

## 기기와 동기화 식별자

다음은 구현 시 사용할 개념적 레코드다. 실제 SQL/JSON 스키마 및 제한 값은 첫 계약 테스트와 함께 고정한다.

| 필드 | 계약 |
| --- | --- |
| `vault_id` | 논리 동기화 Vault의 UUID. 같은 논리 Vault를 여러 기기에 등록한다. 현재 로컬 경로에 묶인 `VaultIdentityStore`는 로컬 보안 identity로 유지하고 논리 동기화 ID와 명시적으로 연결한다. |
| `device_id` | 설치/프로필 등록마다 고정한 UUID. 서버 계정과 Vault에 바인딩하고 인증에서 검증한다. 복제한 OS 설정을 새 기기로 등록할 때는 다른 ID를 부여한다. |
| `entity_id` | 문서·첨부·폴더의 안정적인 UUIDv7 또는 기존 Object ID. 이름·경로를 바꿔도 유지한다. 신규 ID는 오프라인 생성 가능하다. |
| `revision` | 중앙 서버가 entity마다 확정한 양의 정수. 최초 확정은 1이다. 시간이나 기기 시계에 의존하지 않는다. |
| `base_revision`, `base_hash` | 편집 기준의 확정 revision 및 원본 hash. 신규 entity는 존재하지 않음을 전제로 한다. 삭제·이동도 기준 revision 및 path를 검증한다. |
| `operation_id` | 변경 작업 식별 UUID. 등록된 계정·Vault·기기와 조합해 중복 방지한다. 전송한 payload와 operation ID는 처리 결과를 확인할 때까지 고정한다. |
| `cursor` | 서버의 권한 범위와 변경 로그 위치에 연결된 불투명한 값. 스냅샷·페이지·재시작 이후의 증분 변경에 사용한다. |
| `tombstone` | 삭제한 entity의 ID, 확정 revision 및 삭제 기록. 삭제 이전 revision으로 오래된 기기가 변경을 보내면 검출한다. |

Markdown과 첨부의 원본은 일반 파일이다. 최초 import 시 metadata mapping을 생성한다. 로컬의 SQLite 및 서버의 PostgreSQL에 entity ID와 path 연결을 영속 보존한다. Galaxy와 웹은 각 플랫폼 동기화 저장소에 동등한 mapping을 유지한다. KnowledgeOS의 조회·이동·동기화 identity는 이 mapping을 사용하고 Markdown frontmatter에는 ID 삽입을 요구하지 않는다. 동일 ID의 중복 등록, 같은 경로에 별개 ID 생성, 이동 대상 충돌은 거부한다. 외부 rename의 identity를 확실히 연결할 수 없으면 파일 이름·동일 hash만으로 다른 문서를 합치지 않고 사용자 확인이 필요한 변경으로 보존한다.

## 로컬 저장

데스크톱은 같은 Rust application 및 파일 저장 로직을 사용하고 SQLite를 검색 projection과 별도의 영속 동기화 상태에 사용한다. Galaxy는 app-private 파일 저장소와 영속 메타데이터, React PWA는 사용자·origin·Vault 범위의 IndexedDB를 사용한다.

개념적으로 로컬의 영속 상태는 entity mapping 및 확정 base, working data, 작업 outbox, 적용 journal, 마지막 cursor, 충돌 자료로 이루어진다.

```mermaid
sequenceDiagram
    actor User as 사용자
    participant App as 앱
    participant Store as 로컬 저장소
    participant Sync as 동기화 처리
    participant Server as 중앙 서버
    User->>App: 노트 저장
    App->>Store: journal 및 원본 commit, outbox 기록
    Store-->>App: 로컬 저장 완료
    App-->>User: 저장됨 / 전송 대기
    Note over Sync,Server: 연결 가능할 때
    Sync->>Store: 미확정 작업 및 원본 읽기
    Sync->>Server: operation ID, base, 변경
    Server-->>Sync: 확정 revision 또는 충돌
    Sync->>Store: receipt 및 재시도/충돌 상태 commit
    Store-->>App: 동기화됨 또는 충돌 확인 필요
```

- 같은 논리 Vault에서 KnowledgeOS writer는 한 로컬 데이터 root마다 하나로 제한한다. 앱의 모든 변경과 받은 변경은 같은 경로 검증 및 serialization 규칙을 사용한다.
- 파일과 SQLite의 commit은 하나의 DB transaction으로 묶을 수 없으므로, 적용 전 journal에 operation, 예상 상태·결과 hash 및 복구 원본을 영속 기록한다. 임시 파일 작성·동기화 후 해당 OS가 지원하는 안전한 교체로 게시하고, 마지막 SQLite transaction에서 mapping·outbox 또는 receipt/cursor를 확정한다.
- 강제 종료 후 journal을 먼저 복구한다. 적용 이전 상태인지, 예상 결과와 같은지, 외부 변경으로 달라졌는지 확인해 재개·완료 또는 충돌로 처리한다. 원본·pending 작업을 확보한 후에만 임시 데이터를 정리하고, 실패 중에는 성공 상태를 표시하지 않는다.
- 파일 변경·삭제·이동에 따른 링크 갱신은 기존 Vault 작업을 사용하되 여러 파일을 바꾸는 경우 변경 묶음 전체에 대한 base와 복구 자료를 기록한다. API의 읽기·검색에 중간 상태를 노출하지 않도록 잠금 및 projection 갱신 순서를 검증한다. journal의 변경 목록 전체가 반영됐음을 검증하고 완료한다. 복구 중 외부 편집이 발견되면 예상 상태와 일치하는 항목만 처리하고 해당 원본과 미완료 작업을 충돌로 보존한다. 외부 편집기의 파일시스템 직접 조회는 여러 파일의 저수준 교체 중간 상태를 순간적으로 관측할 수 있다.
- 외부 편집기나 local Agent가 직접 수정한 파일은 filesystem watcher와 시작 시/동기화 직전 reconciliation으로 확인한다. 마지막 확인 hash와 실제 바이트를 비교해 변경을 outbox에 넣고, 네트워크로 받은 변경으로 발생한 watcher event는 적용 journal의 기대 hash와 대조한다. 검색 인덱스의 변경감지 결과는 원본 검증 없이 전송 근거로 사용할 수 없다.
- outbox는 편집 기준 원본과 제출 예정 원본의 immutable snapshot 또는 검증 가능한 참조를 유지한다. 이후 working file이 다시 수정·이동되어도 기존 작업의 바이트 및 base를 복원할 수 있어야 한다. 같은 entity의 연속 로컬 편집은 미전송 상태에서 병합할 수 있다. 최초 요청이 전송된 후에는 해당 payload를 고정하고 이후 변경은 별도 후속 작업으로 저장한다. 서버 receipt를 받은 뒤 후속 작업의 base를 갱신한다. 순서에 의존하는 작업은 의존 작업 처리 결과를 기다린다.

독립형 Vault에서 동기화를 활성화할 때 기존 로컬 원본을 스냅샷으로 등록·비교한다. 비어 있는 중앙 Vault로 최초 게시하거나 비어 있는 로컬 Vault로 내려받는 단계부터 검증한다. 양쪽에 기존 자료가 있는 경우 양쪽을 staging에 보존한다. 동일 canonical path와 동일 hash의 유일한 파일만 기존 중앙 ID에 연결한다. 같은 경로의 다른 내용 또는 다른 경로에 같은 내용이 있는 경우 사용자 확인으로 연결·별도 import·이름을 결정한다. 1차 구현은 한쪽이 빈 Vault인 등록을 우선 검증하고 양쪽 기존 자료 import는 이 별도 검증 후 지원한다. 사용자 동의 없이 한쪽 파일 트리를 덮어쓰지 않는다.

## HTTPS 동기화 프로토콜

아래는 설계할 API의 역할이며 현재 제공되는 endpoint는 [API 명세](../specs/api.md)에서 확인한다. JSON envelope는 버전, 인증 scope, operation ID 및 revision을 포함하고 원본 바이트는 크기 제한과 SHA-256 검증을 적용한다. 작은 Markdown은 원문 UTF-8을 전달하고, blob·첨부는 별도의 제한된 전송과 참조를 사용한다.

| 경로 후보 | 역할 및 제한 |
| --- | --- |
| `POST /api/sync/v1/devices` | HTTPS로 계정 인증 후 Vault와 기기를 등록한다. 기기 자격을 별도 발급하고 폐기 가능하게 구성한다. |
| `GET /api/sync/v1/snapshot` | 허용된 entity 목록·현재 path·revision·hash·원본 참조를 일관된 snapshot cursor와 페이지로 제공한다. |
| `GET /api/sync/v1/changes?cursor=...` | 확정된 변경을 서버 순서대로 페이지 단위 수신한다. 계정·Vault·권한 범위 검증을 매 페이지 적용한다. |
| 동기화 원본 전송 | 서버가 허용한 entity revision 또는 업로드 operation에 연결된 blob/첨부만 조회·임시 업로드한다. 전송 중단 시 재시도하고 digest·크기가 일치해야 게시한다. |
| `POST /api/sync/v1/operations` | create, replace, move, trash, restore 및 Object 갱신을 base와 함께 제출한다. 링크 갱신 등 여러 대상에 걸친 작업은 하나의 논리 작업으로 제출한다. |

### 최초 내려받기 및 변경 교환

1. 계정으로 기기를 등록하고 허용된 폴더 및 자료를 보관 대상으로 선택한다. 서버는 해당 범위와 Vault에 바인딩된 snapshot cursor를 생성한다.
2. 스냅샷은 고정된 revision/hash의 원본을 참조한다. 페이지를 순서대로 받으며 원본 바이트와 hash, manifest 및 경로를 검증해 staging에 저장한다. 실패하면 같은 스냅샷을 이어받거나 만료된 경우 새로 받는다.
3. 유효한 파일의 로컬 게시, identity 기록 및 snapshot cursor를 확정한 뒤 그 이후 변경을 순서대로 받는다. 도중에 서버가 변경돼도 누락되지 않아야 한다.
4. 연결 시 권한·버전·Vault를 재확인한다. 최신 변경을 pull하고 미전송 작업을 base와 함께 push한다. 충돌하지 않는 로컬 상태만 받은 변경으로 교체한다. 로컬 미전송 편집이 있으면 working file을 유지하고 서버 새 revision 및 편집 기준 원본을 충돌 자료로 보존한다. cursor는 이 자료가 영속한 경우에만 전진할 수 있다. 이후 자신의 작업을 포함한 변경 feed 및 receipt를 적용해 최신 cursor까지 수렴한다.
5. 앱 실행·재연결·사용자의 동기화 요청이 작업 시작 조건이다. 연결 가능한 동안에는 자동 재시도하고 반복 실패에는 제한된 backoff를 적용한다. 사용자 일시 중지, 권한/인증 오류에서 전송을 보류하며 로컬 작업을 계속한다. Android와 PWA의 백그라운드 실행 가능 여부에 따라 실제 자동 동기화 시점이 달라지므로 앱이 다시 활성화될 때도 pending 작업을 처리한다. 중앙 서버와 클라이언트는 부분 실패 후 동일 작업을 재개한다. 로컬 저장은 연결 여부와 무관하게 계속한다. UI에서 `전송 대기`, `동기화 중`, `동기화됨`, `충돌`, `권한/인증 만료`를 구분한다.

### 서버 확정과 재전송

- 서버는 현재 기기 및 계정 권한을 먼저 검증하고 같은 account·Vault·device·operation ID에 대해 정규화된 payload digest와 확정 receipt를 영속 기록한다. 동일 ID·같은 payload는 동일 결과를 돌려주며 다른 payload는 충돌로 응답한다.
- 모든 push 직전에 서버 권한, canonical path, 현 revision/hash 및 실제 원본을 검증한다. 같은 entity에 대한 동시 push는 원자적인 비교 및 직렬화로 하나만 확정한다. 성공 응답 전 journal 복구에 필요한 원본과 PostgreSQL의 revision·receipt·변경 로그를 확정한다.
- 서버 REST, AI 승인 작업, 외부 편집기 변경에도 동기화 가능한 확정 revision과 변경 로그가 필요하다. 적용 경로가 변경 로그를 누락하면 동기화의 완료 조건을 충족하지 못한다.
- 동기화된 Markdown 및 첨부의 확정 revision은 가변 파일 path와 함께 원본 hash로 지정한 읽기 가능한 immutable revision 바이트를 유지한다. 기존 BlobStore의 content-addressed 저장을 활용한다. 파일시스템의 사용자 작업 원본 및 해당 revision 참조를 journal로 연결하고, 이미 제공한 snapshot의 원본을 보존한다.
- 변경 페이지는 권한이 허용된 entity와 필요한 삭제/범위 이탈 사건만 포함한다. scope 변경 시 이전 cursor를 무효화하거나 이전에 전달한 ID에 한정해 회수 사건을 전달한다. 권한 밖의 새 path, 제목, blob 또는 존재 여부를 공개하지 않는다.
- cursor는 받은 페이지의 모든 원본·metadata와 충돌 자료를 로컬에 commit한 뒤 전진시킨다. 응답 유실·부분 다운로드·재기동에서 동일 변경의 재적용은 멱등이어야 한다. cursor가 만료되거나 서버 복원으로 더 이상 유효하지 않으면 outbox를 보존한 채 재스냅샷을 받아 비교한다.
- revision의 과거 원본, receipt 및 tombstone은 활성 기기가 소비할 수 있는 기간 동안 보존한다. 보존 기간 및 상한은 합성 복구·용량 검증 후 확정한다. 그보다 오래 연결하지 않은 기기는 재스냅샷과 pending 변경 검토를 거친다.

데스크톱과 Galaxy, 후속 React 오프라인 보관 기능이 동일한 snapshot·cursor·operation 프로토콜을 사용한다. 웹의 기존 온라인 API는 기존 계약을 유지하며 온라인 작업도 중앙 변경 로그를 생성한다.

실시간 연결(WebSocket 등)이나 push 알림은 변경을 수신할 시점을 알려주는 선택 기능이다. correctness는 재시도 가능한 snapshot·cursor·operation 계약으로 확보한다.

## 충돌과 삭제

| 상황 | 처리 |
| --- | --- |
| 동일 base에서 수정 | 첫 성공만 서버 revision으로 확정한다. 나머지는 서버 최신과 로컬 편집/기준 원문을 모두 보존해 사용자가 합치거나 선택한다. |
| 같은 내용의 재전송 | ID 및 digest가 같으면 이전 receipt를 반환한다. |
| 동시에 같은 경로에 생성 | entity ID가 다르면 경로 충돌을 표시한다. 사용자 확인 후 새 path로 이동할 수 있다. |
| 로컬 편집 중 원격 이동 | entity ID 기준으로 이동 여부를 판단한다. 경로·링크 묶음이 충돌하면 원본과 pending 상태를 함께 유지한다. |
| 삭제와 수정/이동 경쟁 | tombstone 및 base를 검증한다. 삭제된 ID를 stale update로 자동 재생성하지 않고 복원 또는 새 문서 여부를 확인한다. |
| 정상 삭제·복원 | 기존 `_trash/` 저장 정책을 활용하여 원본과 삭제 기록을 보존한다. 복원은 해당 ID의 최신 tombstone을 base로 삼고 목적지가 비어 있거나 사용자가 다른 경로를 선택해야 한다. |
| 이름/Unicode/파일시스템 충돌 | 이식 가능한 경로 정책에 따라 해당 entity를 충돌 목록에 남긴다. 원문과 논리 path를 보존하고 사용자 확인 후 이름을 변경한다. |
| Ink·Voice 변경 충돌 | 기존 Object 원본 blob을 immutable로 보존하고 서로 다른 manifest/원본 참조를 유지한다. 명시적인 revision 선택 또는 복제본 생성으로 해결한다. |

충돌 자료는 사용자 원문과 가장 최근 중앙 revision을 연결하며, 재시작 뒤에도 복구할 수 있어야 한다. 자동 text 3-way merge는 동일 base 원본을 확보하고 겹치지 않는 수정만 합치는 별도 gate 이후 도입한다. 한쪽 편집본을 자동으로 폐기하거나 시간 기준 last-write-wins를 적용하지 않는다.

## 권한과 오프라인 보관

- 중앙 서버의 계정·Vault·scope가 동기화의 기준이며 동기화 기기 인증(`Authorization: Bearer <device_token>` 또는 브라우저 PWA용 `HttpOnly` 세션 쿠키 + `X-KnowledgeOS-Device-Id`)과 실시간 계정 권한을 매 요청에 검증한다. 호스팅 모드의 계정 테이블은 TTL 주기로 동적 재조회된다. 비밀번호/로그인 키는 OS 보호 저장소(Galaxy는 `AndroidKeyStore` AES-256-GCM)로 관리하고 로그나 command line, 브라우저 IndexedDB에 평문으로 남기지 않는다.
- 로컬 동기화 제어 경로(`/api/sync/v1/local/*`)는 호스팅 서버에 마운트하지 않으며, 데스크톱 내장 로컬 코어가 루프백 바인딩 + `KNOWLEDGEOS_ENABLE_LOCAL_SYNC_API=1`로 기동할 때만 활성화한다. 활성화 시에도 모든 경로에 계정 `scope_root` 경계를 방어적으로 재검증한다.
- 기기 로컬 계정 및 중앙 서버 인증 상태는 독립적으로 관리한다. 최초 서버 연동 후 연결을 잃어도 승인된 Portable 사본의 기존 로컬 작업은 계속 가능하다. 중앙 인증 만료 시 전송을 보류하고 재인증을 요구한다.
- 로컬에서 읽기 전용으로 전달된 사본의 앱 편집을 제한한다. OS 사용자가 직접 파일을 편집할 수 있으므로 모든 서버 writer가 push 권한을 재검증한다.
- 새 권한이 적용될 때 scope 밖 다운로드·검색 projection·첨부 접근을 정지하고 앱이 관리하는 내려받은 사본은 정책에 따라 접근을 정지하거나 격리한다. 사용자가 관리하는 일반 Vault 파일의 정리·내보내기는 승인 절차를 적용한다. 미전송 편집은 사용자에게 회수/내보내기 선택을 제공하고 중앙에는 전송하지 않는다. 이미 복사된 사용자 파일을 원격에서 완전 삭제할 수 있다는 보장은 없다.
- 브라우저의 offline 자료는 계정·origin·Vault별로 저장하며 사용자 선택 자료만 캐싱한다. 로그아웃 또는 계정 변경 후 다른 계정이 열지 못하도록 한다. 저장 공간 eviction과 브라우저 삭제는 UI에 명시하며, 보안상 허용되는 보관 범위와 로컬 열람 조건을 검증한 뒤 기능을 활성화한다. 인증 API 응답을 service worker 공통 캐시에 넣지 않는다.

## 복구 계약

원본 파일의 백업과 기기 간 변경 복제는 서로 다른 목적을 가진다. 중앙 백업은 같은 복구 지점의 Vault/첨부/Object 원본과 PostgreSQL의 권한·identity·revision·receipt·변경 로그·tombstone을 포함한다. 로컬 백업은 아직 서버가 확인하지 않은 원본·outbox·journal·conflict 및 SQLite 상태를 추가로 보존한다. 검색 DB는 재생성할 수 있다.

서버 복원 이후 기존 기기가 stale cursor나 이미 송신한 operation을 가져올 수 있으므로, 서버 변경 로그의 세대 또는 복구 지점을 확인하고 필요 시 재스냅샷 및 pending 검토를 요구한다. 로컬만 존재하는 작업을 덮어써서는 안 된다. [백업 정책](../specs/vault-and-backup-policy.md#git-버전-관리와-백업-정책) · [Object 복구 계약](../specs/object-storage.md#공통-백업--복구-지점)

검증할 장애 시나리오와 플랫폼별 구현 순서는 [로드맵](../product/roadmap.md) 및 [TODO](../../TODO.md)에 둔다.
