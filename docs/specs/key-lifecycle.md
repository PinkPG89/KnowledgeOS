# Secure Key Lifecycle 계약

- 상태: Accepted — 핵심 도메인·SQLite v5·Unix IPC·API 구현 완료, OS 확장 진행 중
- 갱신: 2026-12-19
- 범위: protected object index와 Secure Vault key management

Local-first Portable Vault의 로컬 API 인증 및 서버 동기화 기기 등록은 [아키텍처](../architecture/overview.md#데스크톱-공통-구조)와 [데이터 모델과 동기화 계약](../architecture/data-and-sync.md#권한과-오프라인-보관)을 참고한다.

## 1. 실행 환경별 Key 경계

backend host key, 모바일 capture key와 container secret을 하나의 구현으로 취급하지 않는다.

| 실행 환경 | key 경계 | 현재 상태 |
| --- | --- | --- |
| Windows native backend | Windows Credential Manager (`keyring 3.6.3`) | `GuardedOsSecretStore` 구현, named pipe IPC 예정 |
| Linux desktop backend | Secret Service (`keyring 3.6.3`) | `GuardedOsSecretStore` + Unix IPC 구현 |
| macOS native backend | Keychain adapter 미도입 | `is_native_keyring_supported() == false`, 안전한 fail-closed 비활성화 (계약 테스트는 `InMemoryCredentialBackend` 주입) |
| Galaxy Android / Web PWA | Android Keystore / Web Crypto + IndexedDB | 설계 경계 확정, Secure Vault adapter 미구현 |
| Docker / headless Linux | explicit unseal 또는 external secret provider | 미결정, fail-closed |

`backend/Cargo.toml`은 Rust 1.89 MSRV에서 `keyring` 의존성을 Linux/Windows 타깃으로 한정해 macOS/미지원 환경의 불필요한 의존성 결합을 제거하고, `CredentialBackend` trait으로 플랫폼 경계를 추상화한다.

참고: [Android Keystore](https://developer.android.com/privacy-and-security/keystore) · [Web Cryptography Level 2](https://www.w3.org/TR/webcrypto/#concepts-key-storage) · [keyring](https://docs.rs/keyring/3.6.3/keyring/) · [fs4](https://docs.rs/fs4/1.1.0/fs4/)

## 2. 핵심 구현 계약

### 식별자와 Non-Secret Metadata Store (`key-metadata.sqlite`)

- **도메인 계약**: path와 분리된 UUIDv7 `VaultId`, `KeyId`, `KeyPurpose`, `KeyState`, `KeyMetadata`, `ActiveKeyPointer`. 잘못된 상태 전이·시간 역행·0 revision/generation은 deserialize 단계에서도 거부한다.
- **`key-metadata.sqlite` (`backend/src/infrastructure/key_metadata_store/`)**:
  - key material 없이 non-secret metadata, operation journal, append-only audit event만 보관한다.
  - 검색 인덱스와 달리 **durable source**이므로 손상·schema version 불일치 시 자동 삭제/rebuild하지 않고 fail-closed한다.
  - Unix `0600`, `STRICT` table, foreign key, `synchronous=FULL`, `BEGIN IMMEDIATE` 직렬화를 적용한다.
  - schema v5(v1~v4 무손실 마이그레이션 포함)가 journal stage와 terminal outcome(`succeeded`, `abandoned_present`, `abandoned_missing`, `abandoned_cleaned`)을 기록한다.
  - terminal journal과 audit event는 자동 prune하지 않고 무기한 보존한다.

### Vault Identity와 OS Secret Store

- **`VaultIdentityStore` (`vault-identity.json`)**: stable `VaultId`와 local provisioning token locator(`KeyId`), canonical Vault path의 domain-separated SHA-256 binding만 저장한다(secret 미포함, `0600`, cross-process lock, 손상 시 fail-closed). 다른 Vault가 같은 state root를 재사용하는 것을 차단하며, 실제 Vault 이동에는 별도 승인 rebind가 필요하다.
- **`GuardedOsSecretStore` / `GuardedOsKeyringStore` / `LocalProvisioningTokenStore`**:
  - Vault 암호화 키(`io.knowledgeos.secure-vault`)와 로컬 프로비저닝 토큰(`io.knowledgeos.local-provisioning`)의 namespace를 분리하고 account locator는 `<vault-namespace>:<key-id>`(ASCII 문자·숫자·`.`·`_`·`-`)를 사용한다.
  - `keyring`의 native `set_secret`은 기존 항목을 덮어쓸 수 있으므로, canonical state root의 `keyring-write.lock`(`fs4` exclusive file lock, `0600`, symlink 거부) 안에서 존재 확인 → write → 즉시 read-back byte identity 검증을 수행해 create-only single-writer를 보장한다.
  - key는 정확히 32-byte `Zeroizing<[u8; 32]>`이며 `OsRandomKeyGenerator`(OS CSPRNG)로 생성한다.
- **Trusted Bootstrap**: 일반 server startup과 unauthenticated HTTP 요청은 OS credential을 읽거나 생성하지 않는다. `knowledgeos-backend bootstrap-local-auth`(추가 인자 전부 거부) 실행 모드에서만 bounded blocking worker(최대 2 permit)로 create-only 초기화를 수행하며 secret 없는 `VaultId` receipt만 반환한다.

### Native Session Handoff, Unix IPC 및 HTTP API

- **권한 분리**: `TrustedLocalSessionHandoffIssuer`(private IPC 전용)와 `LocalSessionGateway`(HTTP 교환·검증·폐기 전용)를 타입으로 분리한다. 장기 provisioning token은 브라우저에 전달하지 않는다.
- **Unix IPC (`native-ipc/session-handoff.sock`)**: `native-ipc/` `0700`, socket `0600`, 동일 owner 확인, Tokio `peer_cred()` UID 일치 시에만 41-byte 고정 바이너리 프레임(`version(1) || handoff(32) || expires_at_be(8)`)을 발급한다. 기본값: handoff TTL 30초·pending 8개, session TTL 15분·active 8개.
- **HTTP 경계** (exact `Origin` 검증 + `Cache-Control: no-store, private`):
  - `POST /api/native/session/exchange`: 64자리 lowercase hex handoff를 1회 소비해 `knowledgeos_local_session` 쿠키(`HttpOnly; SameSite=Strict; Path=/api/native; Max-Age=900`, HTTPS 시 `Secure`)를 발급(`204`).
  - `POST /api/native/provisioning/challenges`: active Vault에 묶인 256-bit confirmation challenge 발급(TTL 2분, 최대 32개, 서버 메모리 보관, 재시작 시 fail-closed).
  - `POST /api/native/provisioning/execute`: exact confirmation을 consume-before-verify로 1회 소비하고 `ExplicitKeyProvisioningApproval`(non-Clone/Copy)을 `KeyLifecycleService`에 즉시 전달한다. 정상 완료 `200`, rotation pointer commit 후 이전 키 retirement만 남은 경우 `202` (`retirement_pending=true`), 불명확 상태는 `key_operation_review_required`.
  - `GET /api/native/provisioning/status`: key material 접근 없이 `uninitialized`/`ready`/`review_required`와 `retiring_keys`, journal 교차 관찰 상태(`secure_state_unknown`, `publish_incomplete`, `committed_needs_journal_repair`)를 반환한다.
  - `RECONCILE` / `RESUME` / `ABANDON` / `DELETE-ORPHAN`: 각각 exact confirmation과 상태 재검증을 거쳐 명시 승인 기반으로만 실행하며 자동 복구 mutation이나 자동 삭제는 금지한다.
  - `GET /api/native/provisioning/audit`: Vault 범위의 append-only terminal audit event를 stable sequence cursor로 최대 100개씩 read-only export한다.
- **Trusted Origin 규칙**: Loopback bind 기본값은 `http://<bind-address>`. Non-loopback bind는 exact `KNOWLEDGEOS_TRUSTED_ORIGIN`(HTTPS 또는 명시적 loopback HTTP)을 필수 지정해야 하며 미충족 시 startup을 거부한다.

## 3. Key 용도 분리와 상태 전이

현재 키는 재생성 가능한 `object-index.sqlite` payload 보호에만 사용한다. 향후 원본 보호는 다음 계층과 사용자 승인 encrypted recovery package를 사용한다.

```text
OS / external secure store
└── Vault KEK
    ├── wrapped object DEK
    ├── wrapped media DEK
    └── wrapped index key
```

```text
Provisioning -> Active -> Retiring -> Retired
                    |                    |
                    +------ Lost --------+
```

- `Provisioning`: secure store 생성 완료, active pointer 미게시.
- `Active`: 새 ciphertext seal용 현재 키.
- `Retiring`: 기존 ciphertext read만 허용, 신규 write 금지.
- `Retired`: 참조 ciphertext 0 및 recovery 확인 완료.
- `Lost`: secure store와 recovery package 모두에서 찾지 못한 키(자동 재생성·자동 상태 복귀 금지).

## 4. Crash-Safe Operation 절차

### 최초 Provision

1. stable `VaultId`, 새 `KeyId`, OS CSPRNG 32-byte key 생성.
2. secure store 외부 효과 전 journal을 `planned`로 durable 기록.
3. OS secure store create-only 기록(`secure_created`) → 즉시 read-back identity 검증(`verified`).
4. SQLite 단일 트랜잭션에서 metadata insert(`metadata_inserted`) 및 active pointer CAS publish(`active_published`) → `completed`.

Journal 전이는 인접 단계 CAS만 허용하며, 중간 실패 시 어떤 상태에서도 키를 자동 삭제하거나 동일 ID로 재생성하지 않는다.

### Rotation

1. 기존 `Active` 키를 유지한 채 새 키를 provision하고 active pointer를 CAS로 교체한다.
2. 재생성 가능한 인덱스를 새 키로 rebuild하고 기존 키 참조가 0인지 검증한다.
3. recovery drill 뒤 기존 키를 `Retired`로 전환한다. OS secure store 삭제는 별도 사용자 승인 작업이다.

## 5. 구현 현황 및 다음 단계

- **완료**: 도메인 계약, `key-metadata.sqlite` v5(journal + append-only audit), `KeyLifecycleService`, `GuardedOsSecretStore`/`GuardedOsKeyringStore`(`CredentialBackend` 추상화 + macOS fail-closed), `VaultIdentityStore`, `LocalProvisioningTokenStore`, `bootstrap-local-auth`, `NativeProvisioningResources`/`Runtime`, Unix IPC, session exchange/challenge/execute/status/reconcile/resume/abandon/delete-orphan/audit API.
- **다음 단계**:
  1. 명시적 archival manifest와 export 무결성 검증 정책
  2. Windows named pipe DACL·macOS Keychain·Android Keystore/Web Crypto 어댑터 및 Vault rebind
  3. Docker explicit unseal, encrypted recovery package, 원본 media envelope encryption
