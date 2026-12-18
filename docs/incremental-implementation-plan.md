# Incremental Implementation Plan

- 상태: Knowledge Object 전환 전 legacy implementation baseline
- 최종 갱신: 2026-08-17

초기 A–E Track 및 세부 작업 ID와 구현 이력을 보존한다. 현재 구현 우선순위·완료 상태는 [로드맵](roadmap.md)과 [TODO](../TODO.md), Local-first 계약은 [아키텍처](architecture.md)와 [데이터 모델](data-model.md)을 따른다.

## 전환 안내

이 문서는 Markdown 중심 구현 단위와 완료 이력을 보존한다. 2026-07-28 이후의 active
구현 순서는 [Knowledge Object 점진 전환 계획](knowledge-object-migration-plan.md)과
[Voice Knowledge Object 최소 수직 프로토타입](voice-knowledge-object-prototype-plan.md),
[Ink Knowledge Object 최소 수직 프로토타입](ink-knowledge-object-prototype-plan.md)을 따른다.

- 완료된 C02 tolerant Markdown projection parser는 object의 `note.md`와 Markdown
  projection에 재사용한다.
- 완료된 C03 incremental index sync는 reconciliation과 best-effort projection 정책을
  재사용하되 path 중심 schema를 그대로 확장하지 않는다.
- 기존 미완료 항목은 자동으로 이어서 구현하지 않고 object 전환 phase에서 필요성을 다시
  판단한다.
- Ink prototype은 범용 필기 앱 parity가 아니라 architecture sketch의 spatial evidence,
  optional audio와 승인 기반 ADR/task 생성 workflow를 검증한다. 첫 구현 단위는 source
  schema와 cross-runtime fixture를 고정하는 `I00`이다.
- `I00`의 KnowledgeOS Ink JSON Schema, 16 MiB 선행 byte limit, fixed-point canvas/stroke
  contract, UUIDv7 identity, monotonic sample과 pressure/tilt/orientation 검증을 구현했다.
  Rust valid/invalid fixture contract는 완료했고 Android encoder cross-runtime fixture는
  native UI보다 먼저 별도 단위로 진행한다.
- `ObjectId`, `ArtifactId`, `BlobId`와 strict manifest validation pure domain을 완료했다
  (`78b8176`).
- streaming SHA-256, 크기 제한, immutable publish, deduplication과 failure cleanup을
  포함한 content-addressed `BlobStore`를 완료했다 (`bf00bba`).
- blob reference의 hash/size 선검증, object directory staging, manifest `fsync`,
  atomic rename과 duplicate `ObjectId` conflict를 포함한 최초 object publish를 완료했다.
- bounded strict manifest read, exact-byte `ManifestHash`, revision `+1`과
  `base_manifest_hash` 재검증을 포함한 atomic compare-and-swap update를 완료했다.
- `SensitivityFinding`, `PolicyDecision`, `ReviewItem`과 승인 lifecycle을 포함한 security
  pure domain contract를 완료했다.
- `RetrievalRequest`, `EvidenceRef`, `ContextPack`과 credential 차단·외부 승인·local
  masking을 포함한 기본 local policy engine을 완료했다.
- `RetrievalCandidate`, `RetrievalSource`, `GovernedRetrievalService`를 추가해 source 결과를
  object scope와 policy로 재검증하고 provenance-bearing `ContextPack`으로 조립한다. 외부
  `Deny`/`RequireApproval`에서는 raw evidence를 반환하지 않으며 local credential은
  masked projection이 없으면 fail closed 한다.
- 별도 `object-index.sqlite` lifecycle과 opaque evidence row adapter를 추가했다. row에는
  object/evidence identity와 relevance만 clear metadata로 두고 payload와 masked projection은
  ciphertext 입력으로만 받는다. 이 adapter는 암호화·복호화·key management를 구현하지 않으므로
  Secure Vault 완료로 간주하지 않는다.
- `ProtectedPayloadCodec`, `DecodedRetrievalPayload`, `ObjectIndexRetrievalSource`를 추가해
  scope row 조회, query matching, selective decode, row identity/relevance binding과
  `RetrievalCandidate` 검증을 연결했다.
- `AeadPayloadCodec`을 연결해 `XChaCha20-Poly1305` authenticated envelope를 사용한다. 매번
  새 24-byte nonce를 생성하고 key ID, evidence/object identity, relevance와 projection 목적을
  AEAD associated data로 묶는다. 원본 evidence와 masked projection은 별도 ciphertext로
  저장하며, row metadata와 복호화 payload의 binding을 다시 검증한다.
- `ProtectedKeyProvider`는 key material을 `Zeroizing<[u8; 32]>`로만 반환하고 key ID별 읽기를
  허용한다. 따라서 rotation 중 기존 key ID를 읽을 수 있다.
- crypto boundary 리팩터링으로 application 계층에 섞여 있던 책임을 분리했다.
  `protected_payload`은 codec/key provider port와 decoded DTO, `aead_payload_codec`은
  authenticated envelope 구현, `object_index_retrieval_source`는 protected SQLite adapter와
  application `RetrievalSource`의 조립만 담당한다. 저장 형식과 정책 동작은 변경하지 않았다.
- read-only `OsKeyringProvider`를 추가했다. Windows Credential Manager와 Linux Secret Service에서
  Vault namespace와 key ID로 분리된 32-byte key만 읽고, missing/locked/ambiguous/invalid length를
  key material 없는 typed error로 반환한다. Android PWA와 Docker/headless에는 이 provider를
  자동 적용하지 않는다.
- UUIDv7 `VaultId`와 `KeyId`, key purpose/state metadata, active pointer와 허용 상태 전이를
  pure domain contract로 추가했다. pointer generation은 metadata revision과 분리해 이후
  compare-and-swap 저장 계약에서 사용한다.
- durable `key-metadata.sqlite` adapter를 추가했다. key material 없이 metadata revision CAS와
  `Provisioning -> Active` 전이/active pointer generation CAS를 한 transaction으로 처리한다.
  schema 손상과 version 불일치는 검색 index처럼 rebuild하지 않고 fail-closed하며, current
  pointer가 참조하는 key의 비원자적 retirement를 차단한다.
- create-only secure store와 key generator port를 사용하는 `KeyLifecycleService`를 추가했다.
  zeroizing key 생성, secure create, read-back identity 검증, provisioning metadata, active pointer
  publish 순서를 강제하고 단계별 fault injection으로 orphan/review 상태를 검증했다. rotation
  commit 뒤 retirement 실패는 새 pointer를 포함한 별도 오류로 반환한다.
- OS CSPRNG 구현과 action/Vault/purpose confirmation을 소비하는 non-clone approval capability를
  추가했다. lifecycle service의 public provision/rotate는 approval 없이는 호출할 수 없다. 이
  capability는 startup, HTTP route, remote client에 아직 연결하지 않았다.
- `keyring 3.6.3`의 write는 Linux와 Windows에서 기존 credential을 교체하므로 create-only adapter로
  직접 사용하지 않는다. `GuardedOsKeyringStore`는 canonical state root의 cross-process file lock
  안에서 존재 확인, write, read-back 검증을 수행한다. 같은 state root를 사용하는 KnowledgeOS
  프로세스 간에는 동일 key write가 하나만 성공하고 기존 key는 overwrite backend에 전달되지
  않는다. 외부 credential editor와 서로 다른 state root는 advisory lock의 보호 범위 밖이다.
- 최소 256-bit local authentication token의 digest만 보관하고 발급·소비 양쪽을 인증하는
  `KeyProvisioningChallengeService`를 추가했다. OS CSPRNG 256-bit challenge ID는 action, 전체
  `VaultId`, purpose에 server-side로 바인딩되며 TTL/capacity 제한과 consume-before-verify 정책으로
  성공·오입력·만료 뒤 재사용을 차단한다. 서비스 재시작 시 outstanding challenge는 복구하지 않는다.
- state root에 non-secret `VaultId`와 provisioning token locator를 create-only JSON record로 보존하는
  `VaultIdentityStore`를 추가했다. canonical Vault path의 domain-separated digest binding을 검증해
  다른 Vault가 같은 state root와 secure namespace를 재사용하지 못하게 하고, 손상·schema 불일치·
  symlink를 자동 교체하지 않는다. 실제 Vault 이동은 ID 재생성이 아니라 별도 승인 rebind가 필요하다.
- local authentication token은 평문 파일이 아니라 Vault key와 분리된
  `io.knowledgeos.local-provisioning` OS credential service에 저장한다. guarded cross-process lock,
  create-only preflight, OS CSPRNG, read-back 검증을 재사용하며 경쟁 bootstrap은 하나의 token으로
  수렴한다. 생성자는 credential에 접근하지 않고 명시적 `load_or_create`에서만 읽기·쓰기를 수행한다.
- 중간 리팩터링으로 generic `GuardedOsSecretStore` core와 Vault key용
  `GuardedOsKeyringStore` adapter를 분리했다. local token bootstrap은 더 이상 encryption key용
  `SecureKeyStore` application port를 사용하지 않으며 public key adapter contract와 동작은 유지한다.
- `NativeProvisioningResources` composition root가 active identity와 lazy token store를 조립해
  `AppState::native_provisioning`에 주입한다. startup은 identity/lock file만 준비하고 OS credential은
  읽거나 생성하지 않는다. 준비 실패 시 native key 작업만 비활성화하고 Markdown 핵심 기능과 검색의
  기존 degraded startup 정책은 유지한다.
- `NativeProvisioningRuntime`은 최대 2개의 bounded blocking permit에서 기존 32-byte token만 지연
  로드한다. async request 취소 후에도 실제 blocking 작업이 끝날 때까지 permit을 유지하며, 성공한
  authenticator만 process 수명 동안 한 번 cache한다. runtime은 active `VaultId`에 결합되어 caller가
  action/purpose만 선택할 수 있고 challenge TTL 2분, 최대 32개를 적용한다. token이 없으면 생성하지
  않아 unauthenticated 요청이 credential bootstrap을 유발할 수 없다.
- `knowledgeos-backend bootstrap-local-auth` trusted command를 추가했다. command는 추가 인자를 받지
  않아 token을 process argument로 전달할 수 없고, active Vault에 결합된 credential을 최대 2개의
  bounded blocking permit에서 create-only로 준비한다. 반환·stdout·tracing에는 token을 포함하지 않고
  non-secret `VaultId` receipt만 남긴다. 일반 server startup과 unauthenticated HTTP request는 이
  bootstrap port를 호출하지 않는다.
- 장기 provisioning token을 browser에 전달하지 않는 `LocalSessionHandoff` application contract를
  추가했다. protected native adapter만 `TrustedLocalSessionHandoffIssuer`를 소유하고 HTTP adapter에는
  발급 기능이 없는 `LocalSessionGateway`만 제공한다. handoff와 session은 서로 다른 32-byte CSPRNG
  bearer와 domain-separated SHA-256 digest를 사용한다. handoff는 single-use이며 session은 bounded
  in-memory registry에서 만료·logout 시 제거된다. secret-bearing 타입은 `Debug`, `Clone`, serialization을
  구현하지 않고 `Zeroizing`으로 반환한다.
- Session pair를 `NativeProvisioningResources`에 active `VaultId` 기준으로 조립했다. HTTP에 제공할 수
  있는 accessor는 발급 권한이 없는 gateway뿐이며 issuer는 private IPC server 내부로만 이동한다.
  기본값은 handoff TTL 30초·pending 8개, session TTL 15분·active 8개다.
- Unix 계열 private IPC adapter를 추가했다. canonical state root 아래 `native-ipc/`는 `0700`, socket은
  `0600`을 강제하고 directory/socket owner 일치와 Tokio `peer_cred()` UID를 검증한 뒤에만 handoff를
  발급한다. 응답은 secret 문자열/JSON을 만들지 않는 고정 41-byte binary frame이며 drop 시 생성한
  socket inode가 그대로일 때만 제거한다. 기존 endpoint는 stale 여부를 추측해 자동 삭제하지 않는다.
- Unix IPC accept loop를 production server startup/shutdown watch에 연결했다. Bind 실패는 Markdown
  server를 중단하지 않지만 native provisioning resource 전체를 비활성화한다. 개별 peer/write 실패는
  redacted warning 후 다음 연결을 받고 listener/clock 실패는 daemon을 종료한다. 정상 shutdown은
  HTTP graceful shutdown과 IPC socket cleanup을 함께 수행한다.
- `POST /api/native/session/exchange`는 configured exact `Origin`과 lowercase 32-byte handoff만 받아
  single-use session으로 교환한다. Session bearer는 body에 반환하지 않고 host-only `HttpOnly`,
  `SameSite=Strict`, `Path=/api/native`, `Max-Age=900` cookie로 전달하며 response는 `no-store`다.
  HTTPS origin에는 `Secure`를 붙인다. Non-loopback bind는 명시적인
  `KNOWLEDGEOS_TRUSTED_ORIGIN`이 필요하며 HTTPS 또는 container가 loopback에만 publish하는 명시적
  loopback HTTP origin이 아니면 startup을 거부한다.
- Challenge registry를 장기 token authenticator와 분리해 trusted token caller와 native browser session이
  동일한 bounded pending set을 사용하게 했다. Browser 경로는 검증된 `AuthenticatedLocalSession`의
  `VaultId`를 runtime identity와 다시 비교하며 장기 token을 읽지 않는다.
- Protected native HTTP extractor는 exact `Origin`, 단일 lowercase 32-byte session cookie, server-side
  expiry를 검증한다. `POST /api/native/provisioning/challenges`는 caller가 `VaultId`나 장기 token을
  전달하지 않고 strict action/purpose만 선택해 exact confirmation phrase와 expiry를 발급하며 response는
  `no-store`다.
- Challenge consume과 `KeyLifecycleService` 실행을 한 요청에 결합했으며, approval만 생성하고 버리는
  독립 consume endpoint는 만들지 않았다.
- `POST /api/native/provisioning/execute`가 이 경계를 구현한다. Challenge ID는 access log에 남는 URL이
  아니라 strict JSON body에서만 받는다. Exact
  confirmation은 consume-before-verify로 단 한 번 사용하며 approval capability는 즉시 bounded blocking
  lifecycle runtime으로 이동한다. 성공 receipt는 key ID/purpose/generation만 반환하고 key material은
  노출하지 않는다.
- Rotation pointer commit 뒤 이전 key retirement만 실패한 상태는 blind retry를 막기 위해 `202`와
  `retirement_pending=true`로 명시한다. 그 밖의 부분 실패나 task 결과 불명확 상태는 lifecycle metadata
  확인 전 재시도하지 않는 `key_operation_review_required` 계약을 사용한다.
- Active pointer와 review-required 상태를 확인할 non-secret lifecycle status/readiness API를 추가했다.
- `GET /api/native/provisioning/status`가 authenticated metadata-only snapshot을 제공한다. Purpose별
  `uninitialized/ready/review_required`, active key generation, 정상 `retiring_keys`, 실제 review item을
  분리하며 key material이나 OS credential을 읽지 않는다.
- `key-metadata.sqlite` schema v5에 non-secret durable operation journal을 둔다. Secure create 전에
  `planned`를 기록하고 `secure_created -> verified -> metadata_inserted -> active_published -> completed`를
  인접 단계 CAS로만 전진시킨다. v1 metadata와 pointer는 transaction migration으로 보존한다.
- Status는 미완료 journal을 동일 SQLite snapshot의 metadata/pointer와 교차 확인해
  `secure_state_unknown`, `publish_incomplete`, `committed_needs_journal_repair`로 반환한다. 이 경계는
  secure store를 열거하거나 key material을 읽지 않으며 자동 삭제·재생성을 수행하지 않는다.
- API는 여전히 `metadata_scope=tracked_metadata_only`, `untracked_secure_keys_detectable=false`를 명시한다.
  Status는 관찰 상태에 맞는 `RECONCILE`, `RESUME`, `ABANDON` exact confirmation option만 제공한다.
  Authenticated `POST /api/native/provisioning/reconcile`은 선택 action과 phrase를 request-scoped approval로
  소비한 뒤 review 대상 locator 하나만 secure store에서 probe한다. Key material은 즉시 zeroize하고
  `present/missing`만 반환한다.
- `committed_needs_journal_repair`이고 key가 present인 경우에만 journal을 `completed`로 마감한다.
  Rotation이면 이전 `Active` metadata를 같은 transaction에서 `Retiring`으로 전환하며 이미 Retiring이면
  idempotent하게 유지한다. 요청 action과 관찰 상태가 맞지 않거나 resume 대상 key가 missing이면
  `202 review_required`로 진단만 반환하고 metadata/journal을 변경하지 않는다.
- Schema v5 terminal outcome은 정상 `succeeded`와 `abandoned_present`, `abandoned_missing`,
  `abandoned_cleaned`를 구분한다.
  V2의 기존 completed/incomplete row는 transaction migration에서 각각 `succeeded`/NULL outcome으로
  보존한다. Resume은 present key와 현재 pointer generation을 다시 확인해 metadata insert, active publish,
  rotation retirement와 journal 성공 종료를 한 SQLite transaction으로 처리한다. Abandon은 target
  metadata/pointer가 없을 때만 허용하며 secure key를 삭제하지 않는다.
- Status는 최근 terminal operation 최대 32개와 `secure_cleanup_required`를 제공한다. 따라서
  `abandoned_present` orphan은 journal 종료 후에도 운영자에게 숨겨지지 않는다. 해당 terminal row는
  exact `DELETE-ORPHAN <VaultId> <KeyId>` option만 제공한다. Authenticated reconciliation 요청은
  metadata와 active pointer가 없는 동일 journal row를 다시 확인한 뒤 exact OS credential 하나만
  삭제하고 삭제 후 부재를 검증한다. 삭제 직후 중단된 재시도는 `AlreadyMissing`으로 수렴하며 journal을
  `abandoned_cleaned`로 전이한다.
- Terminal journal은 durable operational history이므로 자동 prune하지 않는다. API의 최근 32개 제한은 조회
  projection일 뿐 durable retention 삭제가 아니다. 자동 retention/archival은 별도 정책과 export 경계가
  정의되기 전까지 금지한다.
- Mutable terminal journal과 별도로 schema v5에 append-only `key_operation_audit_event`를 둔다.
  Terminal outcome과 orphan cleanup outcome은 journal update와 같은 SQLite transaction에서 event로
  append된다. v1~v4 migration은 현재 terminal state를 `origin=migration_snapshot`으로 seed해 실제 v5
  이후의 `origin=recorded` event와 구분한다.
- Authenticated `GET /api/native/provisioning/audit`은 key material 없이 active Vault event를 sequence
  내림차순으로 반환한다. `cursor`는 마지막 반환 sequence보다 오래된 event를 읽는 stable keyset이며
  page size는 1~100이다. Response는 `no-store, private`이고 자동 archival이나 삭제를 수행하지 않는다.
  Windows named pipe ACL adapter와 Android Keystore adapter는 같은 application contract의 별도
  platform 단위로 진행한다.

## 실행 원칙

각 작업 단위는 하나의 명확한 동작만 추가하고, 독립적인 test와 완료 기준을 가진다. Upstream 코드를 먼저 복사하지 않는다. 해당 단위의 contract test를 작성한 뒤 필요한 동작만 KnowledgeOS 언어와 구조로 구현한다.

크기 기준:

- 한 단위는 반나절에서 이틀 안에 완료한다.
- backend와 frontend 변경을 가능하면 분리한다.
- 모든 단위는 rollback 가능한 commit 하나를 목표로 한다.
- 선행 단위가 완료되기 전에는 후속 기능을 섞지 않는다.

## Track A: Filesystem Core

### A01 Backend project skeleton

- 상태: Rust 전환 완료 (2026-07-12)
- 범위: Axum app, typed settings, structured logging, health endpoint
- 참고: Flatnotes의 storage/API 분리 개념
- 산출물: 실행 가능한 backend와 test harness
- 완료 기준: `/api/health` contract test 통과
- 비범위: file CRUD, auth, index

구현 결과:

- Rust 2024 edition, Axum, Tokio, Serde를 적용했다.
- 설정은 `KNOWLEDGEOS_` 환경 변수 prefix를 사용한다.
- `tracing` event를 JSON으로 표준 출력에 기록한다.
- `unsafe`를 금지하고 formatting, test, strict Clippy 검사를 통과했다.
- public API contract test는 실제 TCP port 없이 동일한 Router를 호출한다.

### A02 Canonical path policy

- 상태: 완료 (2026-07-12)
- 범위: relative path parsing과 canonicalization
- 계약: [Path Policy](path-policy.md)
- 허용: nested directory, Unicode, space, underscore system directory, `.md`
- 거부: absolute path, `.`, `..`, NUL/control, `%`, hidden segment, Windows separator, non-Markdown file
- 완료 기준: traversal, encoded traversal, Windows separator test 통과
- 비범위: filesystem read/write

구현 결과:

- OS path와 분리된 `CanonicalPath` value object를 추가했다.
- directory path와 Markdown file path를 `CanonicalPath`, `MarkdownPath` 타입으로 분리했다.
- 위험한 입력을 자동 normalization하지 않고 typed `PathError`로 거부한다.
- Unicode, underscore system directory, traversal, hidden segment, length, extension 경계 테스트를 통과했다.

### A03 Root containment and symlink policy

- 상태: 완료 (2026-07-12)
- 범위: resolved path가 `knowledge/` 내부인지 확인하고 symlink를 거부
- 계약: [Vault Policy](vault-policy.md)
- 완료 기준: root 밖 symlink와 nested symlink test 통과
- 비범위: file content validation

구현 결과:

- 설정 경로와 canonical root를 보관하는 `VaultRoot`를 추가했다.
- root symlink는 startup에서 한 번 해석하고 descendant symlink는 모두 거부한다.
- 존재 대상과 create parent 검증 인터페이스를 분리했다.
- network bind 전에 단일 활성 Vault를 검증하는 fail-fast startup을 적용했다.

### A04 Read file

- 상태: 완료 (2026-07-12)
- 범위: UTF-8 Markdown read, hash, size, modified time
- 참고: Flatnotes의 read contract
- 완료 기준: 정상, 없음, invalid UTF-8, oversized file test 통과

구현 결과:

- `GET /api/files/{*path}`와 공통 JSON 오류 계약을 추가했다.
- 최대 5 MiB UTF-8 원문, SHA-256 hash, byte size, UTC RFC3339 millisecond를 반환한다.
- blocking filesystem read는 Tokio blocking pool에서 실행한다.
- 읽기 중 metadata 변경을 감지하면 한 번 재시도하고 반복 변경 시 conflict를 반환한다.

### A05 Create file

- 상태: 완료 (2026-07-18)
- 범위: parent 확인, exclusive create, UTF-8, size limit
- 참고: Flatnotes의 overwrite 방지
- 완료 기준: create와 duplicate conflict test 통과

구현 결과:

- `POST /api/files`와 `201 Created` 문서 응답 계약을 추가했다.
- 기존 parent만 허용하고 `create_new(true)`로 동시 요청에서도 덮어쓰기를 방지한다.
- UTF-8 byte 제한, write·flush·file `fsync`, 실패한 불완전 파일 정리를 적용했다.
- malformed JSON, parent 오류, 중복, symlink, 크기 제한을 공통 JSON 오류로 반환한다.

### A06 Atomic update with conflict detection

- 상태: 완료 (2026-07-19)
- 범위: `base_hash` 비교, temp write, fsync, atomic replace
- 완료 기준: stale hash는 409, 정상 write 후 hash 변경, 실패 시 원본 보존

구현 결과:

- `PUT /api/files/{*path}`와 전체 문서 응답을 추가했다.
- backend write lock과 교체 직전 hash 재검증으로 동일 base hash 동시 저장을 차단한다.
- 같은 directory의 hidden temp 파일을 동기화한 뒤 atomic rename한다.
- stale hash, temp write 실패, oversized content에서는 원본을 보존한다.
- 외부 local process CAS race와 parent directory `fsync`는 후속 보안·운영 강화 범위로 유지한다.

### A07 Create directory

- 범위: nested directory 생성과 duplicate handling
- 완료 기준: parent 없음, 기존 file 충돌, 정상 생성 test 통과

### A08 Move file or directory

- 범위: rename, 목적지 충돌, subtree self-move 방지
- 참고: Flatnotes rename collision, Many Notes tree move UX
- 완료 기준: file/folder move와 모든 충돌 test 통과

### A09 Trash and restore

- 범위: `_trash/` 이동, collision-free trash name, restore metadata
- 완료 기준: delete 후 원본 부재, trash 존재, restore 성공
- 비범위: retention cleanup

### A10 Lazy tree endpoint

- 상태: 완료 (2026-07-19)
- 범위: 특정 path의 직계 children 조회, directory-first stable sort
- 참고: Many Notes lazy tree
- 계약: [A10 Lazy Tree API Plan](a10-lazy-tree-plan.md)
- 완료 기준: depth 1 응답, hidden/symlink 제외, stable ordering test 통과

구현 결과:

- `GET /api/tree`와 nested `path` query를 depth 1 lazy loading 계약으로 구현했다.
- directory와 lowercase Markdown file만 노출하고 hidden, symlink, special, non-Markdown entry는 제외한다.
- directory-first와 Rust 문자열 오름차순 정렬을 적용했다.
- blocking scan 격리, typed error mapping과 scan race 테스트를 추가했다.

## Track B: Frontend Foundation

### B01 PWA project skeleton

- 상태: 완료 (2026-07-21)
- 범위: Vue 3, TypeScript, router, Pinia, build/test/lint
- 완료 기준: installable shell과 offline fallback 표시
- 비범위: offline editing

구현 결과:

- Vue 3, TypeScript, Vite, Vue Router와 Pinia application foundation을 구성했다.
- app shell precache, install manifest, PWA icon과 사용자 확인 update prompt를 추가했다.
- online/offline 상태를 텍스트로 노출하고 API response는 cache하지 않는다.
- lint, format, type check, component/store test와 production PWA build를 검증했다.

### B02 Responsive app shell

- 상태: 완료 (2026-07-22)
- 범위: desktop 3영역, mobile drawer와 backdrop
- 참고: Many Notes `Show.vue`, `layout.ts`
- 완료 기준: breakpoint 전환과 panel preference component test 통과

구현 결과:

- `64rem` 기준 desktop 3영역과 mobile overlay drawer를 구현했다.
- desktop panel preference만 local storage에 보존하고 mobile drawer 상태는 저장하지 않는다.
- breakpoint 전환 시 일시적인 mobile overlay를 정리한다.
- panel 접근성 속성, 44px touch target과 reduced motion 처리를 추가했다.
- layout store와 workspace component 상태 전환을 unit test로 검증했다.

### B03 Tree state model

- 상태: 완료 (2026-07-22)
- 범위: `nodesByPath`, children, loading, loaded, expanded, selected
- 참고: Many Notes `vaultTree.ts`
- 완료 기준: 중복 load 방지, sort, collapse/expand unit test 통과

구현 결과:

- canonical relative path 기반 node projection과 directory별 lazy state를 구현했다.
- HTTP parsing과 Pinia 상태 전이를 분리하고 API JSON을 runtime validation한다.
- 진행 중 Promise 공유와 loaded 상태 확인으로 동일 directory 중복 요청을 방지한다.
- directory-first Unicode ordering, collapse/expand, failure/retry와 selected node를 unit test로 검증했다.

### B04 Lazy tree UI

- 상태: 완료 (2026-07-22)
- 범위: root load, folder expand, loading/error/retry
- 완료 기준: keyboard 탐색과 mobile touch target 검증

구현 결과:

- responsive navigation panel에 lazy `FileTreePanel`을 연결했다.
- root와 nested loading, error, retry, empty 상태를 구현했다.
- roving tabindex와 Arrow, Home, End, Enter, Space keyboard interaction을 추가했다.
- tree ARIA metadata와 44px touch target을 component test로 검증했다.
- Vite development proxy와 실제 Rust Tree API 연결 smoke test를 통과했다.

### B05 Open file flow

- 상태: 완료 (2026-07-22)
- 범위: path route, file fetch, selected tree sync, mobile drawer close
- 참고: Many Notes file open behavior
- 완료 기준: deep link 새로고침과 mobile drawer test 통과

구현 결과:

- percent-encoded relative path 기반 `/files/:path` deep link를 추가했다.
- Markdown Read API response를 runtime validation하고 request abort와 stale response 차단을 구현했다.
- deep link ancestor를 lazy load해 tree expanded/selected 상태를 복원한다.
- mobile file open 시 route 이동 후 navigation drawer를 닫는다.
- read-only Markdown surface와 loading, error, retry 상태를 제공한다.

### B06 CodeMirror Markdown editor spike

- 범위: large document, Korean IME, iOS composition, toolbar prototype
- 완료 기준: 실기기 검증 기록과 editor 채택 ADR
- 비범위: production save integration
- 진행 상태: 구현과 자동화 검증 완료, iPhone/Android 실기기 검증 대기

### B07 Editor save state machine

- 범위: clean, dirty, saving, conflict, error
- 완료 기준: double save 방지, retry, conflict component test 통과
- 진행 상태: 구현과 자동화 검증 완료

구현 결과:

- Pinia document store가 editor draft와 저장 상태의 source of truth를 담당한다.
- `PUT /api/files/{path}`에 content와 base hash를 전송하고 성공 snapshot을 반영한다.
- 저장 중 추가 입력을 보존하며 중복 HTTP update를 차단한다.
- `write_conflict`에서 local draft를 유지하고 자동 overwrite하지 않는다.
- retryable error, `Ctrl/Cmd+S`, browser 이탈 경고와 내부 route 전환 확인을 제공한다.
- autosave는 B08 browser draft recovery 이후로 보류한다.

### B08 Browser draft recovery

- 범위: path+base hash draft, resume/discard UI
- 참고: Flatnotes `Note.vue`
- 완료 기준: reload recovery와 remote-change conflict test 통과
- 진행 상태: 구현과 자동화 검증 완료

구현 결과:

- native IndexedDB `knowledgeos/drafts` repository에 path, base hash, content와 timestamp를 저장한다.
- 같은 server hash의 draft는 resume/discard UI로 복구한다.
- server hash가 달라진 draft는 자동 적용하지 않고 recovery conflict로 격리한다.
- pending write는 route 전환과 browser background 시 best-effort로 flush한다.
- server save 성공 후 browser draft를 제거하고 저장 중 추가 입력은 새 base hash로 다시 기록한다.
- storage read, write와 delete 실패가 server document load나 local draft를 제거하지 않도록 처리한다.

### B09 Document create UI

- 범위: tree inline create, exclusive Create API 연결, tree refresh와 document open
- 완료 기준: validation/creating/error/success와 open flow test 통과
- 진행 상태: 구현 및 자동화 검증 완료

구현 결과:

- focus/selected tree node에서 parent directory를 결정하고 filename만 입력받는다.
- `.md`를 자동 추가하고 빈 Markdown 문서로 생성한다.
- A05 `POST /api/files`의 duplicate/missing parent 오류를 구조화된 상태로 표시한다.
- 성공 후 parent directory를 force refresh하고 기존 route 기반 editor open flow를 재사용한다.
- Escape/cancel, keyboard focus와 mobile tree drawer 동작을 지원한다.

### Stabilization checkpoint

- 범위: tree view projection/action context, document navigation workflow, tree 표시 component 분리
- 완료 기준: 사용자 동작과 API contract 변경 없이 전체 frontend 검증 통과
- 진행 상태: 리팩터링 및 자동화 검증 완료
- 상세 계획: [Stabilization Refactor Plan](stabilization-refactor-plan.md)

## Track C: Search Projection

### C01 Index schema and lifecycle

- 범위: SQLite FTS5 schema version, create, destroy, rebuild
- 참고: Flatnotes index lifecycle
- 완료 기준: DB 삭제 후 full rebuild test 통과
- 진행 상태: schema lifecycle 구현과 자동화 검증 완료

구현 결과:

- `KNOWLEDGEOS_STATE_ROOT`를 Vault와 분리하고 `<state-root>/index.sqlite`를 사용한다.
- `PRAGMA user_version = 1`, strict documents table과 Unicode FTS5 table을 생성한다.
- version mismatch와 불완전 schema는 삭제 가능한 projection으로 폐기·재생성한다.
- DB 삭제와 손상 후 destroy/rebuild lifecycle을 제공한다.
- index 초기화 실패 시 Markdown API는 degraded mode로 계속 시작한다.
- C01 rebuild는 최신 빈 schema 복구이며 filesystem population은 C02/C03에서 연결한다.

### C02 Markdown projection parser

- 범위: title, body, frontmatter tags, links, hash 추출
- 완료 기준: malformed frontmatter가 file CRUD를 막지 않음
- 진행 상태: tolerant projection parser 구현과 자동화 검증 완료

구현 결과:

- frontmatter `title`, 첫 H1, filename stem 순서의 title fallback을 적용한다.
- valid YAML frontmatter는 canonical JSON으로 변환하고 본문 projection에서 제외한다.
- malformed 또는 닫히지 않은 frontmatter는 진단 상태만 남기고 전체 원문을 body로 유지한다.
- frontmatter 및 inline tag를 정규화·중복 제거하고 code와 URL fragment를 제외한다.
- Markdown link, image, wiki link와 wiki embed를 문법 종류와 함께 추출한다.
- parser는 filesystem과 SQLite에 접근하지 않으며 C03에서 index sync와 연결한다.

### C03 Incremental index sync

- 범위: create/update/delete/move projection 갱신
- 완료 기준: 원본과 index drift reconciliation test 통과
- 진행 상태: incremental sync와 startup reconciliation 구현 및 자동화 검증 완료

구현 결과:

- Create/update 성공 snapshot을 application service에서 tolerant parser와 SQLite FTS
  transaction으로 연결했다.
- Delete와 move가 재사용할 수 있는 path projection transaction contract를 추가했다.
- Startup마다 Vault source와 documents/FTS row를 비교해 insert, update와 stale delete를
  조정한다.
- `_trash/`, hidden path, symlink와 non-Markdown file은 검색에서 제외한다.
- Index 장애는 구조화된 error로 기록하고 이미 성공한 Markdown 원본 쓰기를 rollback하지
  않는다.

### C04 Search API

- 범위: query, path prefix, limit, snippet, score
- 완료 기준: API contract와 escaping test 통과
- 진행 상태: literal FTS search contract와 자동화 검증 완료

구현 결과:

- `GET /api/search`에 필수 query, optional canonical path prefix와 1–100 limit을 추가했다.
- FTS operator를 quoted literal token으로 escape하고 모든 token을 `AND`로 결합한다.
- BM25 title/tag/body weight, plain snippet과 stable path tie-break를 적용한다.
- Invalid query, prefix와 limit을 공통 JSON error로 반환한다.
- Index degraded와 SQLite query failure는 Markdown API와 분리된 `503 search_unavailable`로
  반환한다.

### C05 Search UI

- 범위: mobile search panel, result keyboard navigation, open result
- 참고: Flatnotes search interaction
- 완료 기준: empty/loading/error/result 상태 test 통과
- 진행 상태: 반응형 search panel과 keyboard interaction 구현 및 자동화 검증 완료

구현 결과:

- topbar에서 검색 패널을 열고 모바일에서는 navigation/inspector drawer와 상호 배타적으로
  동작한다.
- 명시적 submit, request cancellation과 runtime response validation을 적용한다.
- initial/loading/empty/error/result 상태를 분리하고 실패 시 재시도를 제공한다.
- 결과는 Arrow/Home/End로 이동하고 Enter 또는 pointer로 Markdown 문서를 연다.

## Track D: External Change Safety

### D01 Filesystem watcher

- 범위: external create/update/delete/move event 정규화
- 완료 기준: burst debounce와 atomic replace event test 통과

### D02 UI invalidation channel

- 범위: SSE 기반 path invalidation
- 완료 기준: 열린 파일 외부 변경 알림과 tree refresh test 통과

### D03 Conflict review flow

- 범위: local draft, server content, base content 비교 UI
- 완료 기준: overwrite 없이 사용자 선택으로만 해결

## Track E: Optional ChatGPT Integration

이 Track은 core filesystem, editor, search와 external change safety가 완료된 뒤 진행합니다.
OpenAI 또는 ChatGPT 연동이 Markdown source of truth와 기본 파일 기능의 완료를 지연시키지
않도록 MVP critical path에서 제외합니다.

### E01 Conversation capture contract

- 상태: Deferred
- 범위: 사용자가 명시적으로 선택한 ChatGPT 대화를 구조화된 Markdown note로 저장
- 기본 형식: summary, decisions, action items, open questions, 선택적 transcript excerpt
- 완료 기준: 중복 요청 방지, size 제한, 인증과 provenance metadata test 통과
- 비범위: 모든 ChatGPT 대화의 자동 수집, browser scraping, ChatGPT history 대체

### E02 Remote AI read adapter

- 상태: Deferred
- 범위: `search`, `fetch`, directory allowlist와 read-only authentication
- 후보: Custom GPT Action 또는 remote MCP gateway
- 완료 기준: 외부 adapter 제거 후에도 Markdown workspace가 완전함
- 현재 코드 상태와 내장 MCP를 선택할 경우의 작업 순서 및 완료 기준은 [내장 MCP 인수인계](development-handoff.md#내장-mcp)를 참고합니다.

### E03 Controlled remote write

- 상태: Deferred
- 범위: create/update action, 사용자 승인, `base_hash` conflict와 audit log
- 선행 조건: A07–A09, D01–D03, authentication policy 완료
- 완료 기준: 승인 없는 write와 stale overwrite가 불가능함

## Operations Gate

### O00 Obsidian Vault migration

- 범위: application metadata 분리, 비파괴 initial copy, checksum 검증, write freeze와 final cutover
- 진행 상태: `/data/AppData/knowledgeos/vault` initial copy와 read-only API 검증 완료, production cutover 대기
- 절차: [Obsidian Vault Migration Plan](obsidian-vault-migration-plan.md)
- 완료 기준: final sync 후 KnowledgeOS Compose mount 전환과 rollback smoke test 통과

### O01 SilverBullet conditional decommission

- 상태: 2026-08-15 완료 — 사용자의 명시적 요청으로 기존 success gate와 rollback window를 적용하지 않고 전체 퇴역
- 범위: feature parity 확인, backup/restore rehearsal, NPM cutover, rollback window와 container 퇴역
- 선행 조건: B06–B08, A07–A09, C01–C05, D01–D03와 운영 success gate 완료
- 데이터 결과: `/data/AppData/obsidian`은 보존했고 SilverBullet 전용 인증 파일과 중복 `index.md`는 명시적 승인에 따라 제거
- 절차: [SilverBullet Conditional Decommission Plan](silverbullet-decommission-plan.md)
- 검증 결과: container, image, Compose, runtime env, 전용 data와 public route 제거 완료; Nginx Proxy Manager 정상 및 port `3010` 미사용 확인

## 우선 실행 순서

다음 순서는 세로 slice보다 기반 위험을 먼저 제거한다.

1. A01 Backend project skeleton — 완료
2. A02 Canonical path policy — 완료
3. A03 Root containment and symlink policy — 완료
4. A04 Read file — 완료
5. A05 Create file — 완료
6. A06 Atomic update with conflict detection — 완료
7. A10 Lazy tree endpoint — 완료
8. B01 PWA project skeleton — 완료
9. B02 Responsive app shell — 완료
10. B03 Tree state model — 완료
11. B04 Lazy tree UI — 완료
12. B05 Open file flow — 완료
13. B06 CodeMirror Markdown editor spike — 실기기 검증 대기

첫 milestone은 `knowledge/`를 안전하게 탐색하고 하나의 Markdown 파일을 읽는 vertical slice다. 쓰기 기능은 path policy와 read contract가 검증된 뒤 추가한다.

## 병렬 진행 원칙

다음 track은 소유 파일과 contract가 분리된 이후 병렬 진행할 수 있다.

- Track A Filesystem Core: `backend/src/domain`, `backend/src/application`, `backend/src/infrastructure`
- Track B Frontend Foundation: `frontend/`
- Track C Search Projection: A04 read contract 확정 이후 시작
- Track D External Change Safety: A06 atomic update contract 확정 이후 시작
- 운영 구성: backend 실행 contract 확정 후 `docker/`에서 병렬 진행

A02와 A03은 같은 path invariant를 다루므로 순차 진행한다. A04와 frontend B01은 병렬 진행할 수 있으며, C와 D는 filesystem contract가 안정되기 전에 시작하지 않는다.

## 첫 단위 결정

A01 시작 전에 아래 결정을 ADR로 고정한다.

- Rust edition과 최소 compiler version
- Axum과 Tokio runtime
- Cargo package layout
- environment configuration precedence
- rustfmt, test, Clippy 품질 gate

결정안은 Rust 2024 edition, Axum, Tokio, Serde, tracing이다. 장점은 낮은 runtime overhead와 compile-time 안전성이다. 단점은 학습 비용과 compile 시간이 증가한다. 대안은 Go이며 개발 속도가 실제 병목으로 확인될 때 ADR을 다시 검토한다.
