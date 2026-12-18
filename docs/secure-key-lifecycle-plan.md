# Secure Key Lifecycle Plan

- 상태: Accepted for incremental implementation
- 작성일: 2026-08-04
- 범위: protected object index와 이후 Secure Vault key management

Local-first Portable Vault의 로컬 API 인증 및 서버 동기화 기기 등록은 [아키텍처](architecture.md#데스크톱-공통-구조)와 [동기화 계약](data-model.md#권한과-오프라인-보관)을 참고한다. 이 문서의 Native key provisioning과 Secure Vault 복제는 OS별 보안 기능 및 검증에 따르는 별도 경계다.

## 결론

backend host key, Android offline capture key와 container secret을 하나의 구현으로 취급하지
않는다.

| 실행 환경 | key 경계 | 초기 계획 기준 |
|---|---|---|
| Windows native backend | Windows Credential Manager | guarded create adapter, API 미연결 |
| Linux desktop backend | Secret Service | guarded create adapter, API 미연결 |
| Android PWA | Web Crypto + IndexedDB | 설계 경계만 확정 |
| Docker/headless Linux | explicit unseal 또는 external secret provider | 미결정, fail closed |

Android Keystore는 native application process를 위한 API다. 초기 Android PWA 방식은 backend Rust key provider와 직접 연결하지 않는다. 이후 Galaxy native 앱이 추가됐고, 해당 앱의 Secure Vault key adapter 및 다중 기기 키 복제는 구현 전이다. Web Crypto specification은 non-extractable
`CryptoKey`를 IndexedDB 같은 storage에 보존할 수 있는 경계를 제공하지만, browser가 hardware
backing을 보장하지는 않는다.

참고:

- [Android Keystore system](https://developer.android.com/privacy-and-security/keystore)
- [Web Cryptography Level 2 — Key Storage](https://www.w3.org/TR/webcrypto/#concepts-key-storage)
- [keyring 3.6.3](https://docs.rs/keyring/3.6.3/keyring/)
- [fs4 1.1.0](https://docs.rs/fs4/1.1.0/fs4/)
- [Microsoft CredWriteW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew)
- [Secret Service CreateItem](https://specifications.freedesktop.org/secret-service/latest-single/#org.freedesktop.Secret.Collection.CreateItem)

## 현재 구현 경계

`OsKeyringProvider`는 저장소를 변경하지 않고 기존 key만 읽는다.

path와 분리된 UUIDv7 `VaultId`와 `KeyId`, `KeyPurpose`, `KeyState`, `KeyMetadata`,
`ActiveKeyPointer` pure domain contract를 구현했다. 이 계약은 key material이나 I/O를 포함하지
않으며, 잘못된 상태 전이·시간 역행·0 revision/generation을 deserialize 단계에서도 거부한다.
active pointer의 generation은 key metadata revision과 분리된 compare-and-swap token이다.

`key-metadata.sqlite`에는 위 non-secret metadata만 저장한다. 이 DB는 검색 index와 달리
key lifecycle의 durable source이므로 손상·schema version 불일치 시 자동 삭제하거나 rebuild하지
않는다. DB는 Unix에서 `0600`, `STRICT` table, foreign key, `synchronous=FULL`로 열며 metadata
revision과 active pointer generation 변경은 `BEGIN IMMEDIATE` transaction으로 직렬화한다.

최초 publish와 rotation은 새 key의 `Provisioning -> Active` 전이와 active pointer CAS를 하나의
transaction에서 commit한다. stale generation은 metadata 전이까지 rollback한다. 현재 pointer가
가리키는 key는 pointer가 먼저 이동하기 전에는 `Retiring` 또는 `Lost`로 바꿀 수 없다.

application 계층에는 `KeyMaterialGenerator`, create-only `SecureKeyStore`,
`KeyLifecycleRepository` port와 `KeyLifecycleService`를 추가했다. 서비스는 key material을
`Zeroizing<[u8; 32]>`로만 유지하며 secure store create 뒤 같은 key를 재조회해 byte identity를
검증한 후에만 metadata를 publish한다. 서비스 자체는 `Debug`를 구현하지 않아 secure-store
구현의 내부 상태가 연쇄적으로 출력되지 않는다.

secure create/read-back/metadata insert/publish 단계의 실패는 review 대상 `KeyId`를 포함한 서로
다른 typed error로 반환한다. 이미 생성됐을 수 있는 secure key는 자동 삭제하지 않는다. rotation
pointer가 commit된 뒤 이전 key retirement만 실패하면 `RotationCommitted`로 새 active pointer를
반환하므로 호출자가 rotation 전체를 다시 실행해서는 안 된다. 현재 구현과 fault injection은 fake
secure store만 사용하며 실제 OS credential store를 생성·변경하지 않는다.

운영 key material 생성에는 OS CSPRNG 기반 `OsRandomKeyGenerator`를 추가했다. entropy 오류는
platform 세부정보를 노출하지 않는 typed error로 fail-closed하며 반환 buffer는 처음부터
`Zeroizing<[u8; 32]>`다.

`KeyLifecycleService::provision/rotate`는 이제 `ExplicitKeyProvisioningApproval` 소유권을 반드시
소비한다. local command가 보여주는 phrase는 action, 전체 `VaultId`, purpose를 포함하며 정확히
일치해야 한다. approval capability는 `Clone`, `Copy`, serialization을 지원하지 않고 action이
다르면 key 생성 전 차단된다. 아직 HTTP route가 없으므로 startup/background worker와 원격
client는 이 경로를 실행할 수 없다. 향후 HTTP 적용 시 phrase echo만으로 인증을 대신하지 않고,
authenticated server-side one-time challenge가 이 capability를 생성해야 한다.

`keyring 3.6.3`의 native `set_secret`은 Linux Secret Service에서 기존 matching item을 갱신하거나
`replace=true`로 생성하고, Windows Credential Manager에서도 같은 target을 교체한다. 따라서
preflight read만 추가한 read-then-write는 process 간 TOCTOU를 해결하지 못하며 create-only port의
구현으로 채택하지 않는다. `OsKeyringProvider`는 계속 read-only retrieval provider로 유지한다.

`GuardedOsKeyringStore`는 동일 canonical state root의 `keyring-write.lock`에 cross-process exclusive
file lock을 획득한 뒤 존재 확인, `keyring` write, 즉시 read-back identity 검증을 수행한다. lock은
`fs4 1.1.0` sync API를 사용하며 Linux와 Windows를 지원하고 crate MSRV는 1.75다. lock file은
symlink와 non-regular file을 거부하고 Unix에서 `0600`으로 제한한다. 서로 다른 store instance가
같은 key를 동시에 생성해도 하나만 write되며 나머지는 `KeyAlreadyExists`로 종료된다.

보장 범위는 같은 state root lock protocol에 참여하는 KnowledgeOS backend/local command 간
single-writer다. 다른 state root를 사용하거나 OS credential store를 직접 수정하는 외부 프로그램은
advisory lock에 참여하지 않으므로 보호 범위 밖이다. local command/API는 반드시 active
`key-metadata.sqlite`와 동일한 canonical state root를 사용해야 한다. adapter 생성은 lock file만
준비하고 credential read/write는 수행하지 않으며, lifecycle service도 아직 startup/API에 연결하지
않았다.

`KeyProvisioningChallengeService`는 local provisioning adapter가 사용할 인증·승인 경계를 제공한다.
최소 256-bit authentication token의 원문은 보관하지 않고 domain-separated SHA-256 digest만 유지하며,
발급과 소비 요청 모두 constant-time 검증으로 생성한 non-clone authentication capability를 요구한다.
challenge ID는 OS CSPRNG가 만든 256-bit 값이고 action, 전체 `VaultId`, purpose가 포함된 exact
confirmation request에 서버 메모리 안에서 바인딩된다. challenge는 TTL과 최대 outstanding 수가
제한되며 confirmation 검증 전에 제거되므로 성공, 오입력, 만료 뒤 모두 재사용할 수 없다. 프로세스가
재시작되면 outstanding challenge가 모두 사라지는 동작은 의도된 fail-closed 정책이다.

`VaultIdentityStore`는 state root의 `vault-identity.json`에 stable `VaultId`와 local provisioning
token locator인 `KeyId`만 저장한다. secret은 포함하지 않는다. record와 전용 lock은 create-only,
cross-process file lock, symlink/regular-file 검사, schema/size 제한을 적용하고 Unix에서 `0600`으로
생성한다. 손상된 record는 자동 교체하지 않는다.

identity record에는 canonical Vault path 원문 대신 domain-separated SHA-256 binding을 보존한다.
같은 state root를 다른 Vault에 잘못 연결하면 fail-closed하여 기존 key/token namespace가 다른 원본에
사용되는 것을 막는다. 대신 Vault root를 실제로 이동하거나 이름을 변경하면 명시적인 rebind 절차가
필요하다. rebind는 `VaultId`를 바꾸는 작업이 아니며, 이전·이후 경로와 사용자 승인을 검증해 binding만
갱신하는 별도 후속 기능으로 둔다.

`LocalProvisioningTokenStore`는 token을 평문 파일에 저장하지 않고
`io.knowledgeos.local-provisioning` OS credential service에 정확히 32-byte로 저장한다. Vault
encryption key의 `io.knowledgeos.secure-vault`와 namespace를 분리한다. identity record의
`(VaultId, token KeyId)`를 locator로 사용하며 기존 guarded cross-process lock 안에서 missing일 때만
OS CSPRNG token을 생성하고 write/read-back 검증한다. 경쟁 프로세스가 먼저 생성하면 overwrite하지
않고 그 값을 다시 읽어 동일 token으로 수렴한다. 현재 테스트는 fake credential backend만 사용해
실제 OS credential을 변경하지 않는다.

중간 리팩터링에서 create-only credential read/write, service namespace, Vault binding,
cross-process lock과 read-back 검증을 application port와 분리된 내부 `GuardedOsSecretStore` core로
추출했다. `GuardedOsKeyringStore`는 이제 Vault encryption key용 `SecureKeyStore` port만 구현하는
얇은 adapter이며, `LocalProvisioningTokenStore`는 이 port를 거치지 않고 secret core를 직접
조합한다. 따라서 token bootstrap이 encryption-key lifecycle 의미에 의존하지 않는다. 기존 public
`GuardedOsKeyringStoreError` 이름은 호환성을 유지하고 generic core에는
`GuardedOsSecretStoreError` alias를 사용한다.

아직 token `load_or_create`와 HTTP route는 연결하지 않았다. token은 URL/query/log에 전달하지 않고
local API의 authorization header에서만 받아야 한다. `AppState`는 서버가 선택한 active `VaultId`를
강제하며, 이후 client가 Vault ID나 token locator를 임의 지정하지 못하게 해야 한다.

`NativeProvisioningResources` composition root가 durable identity와 lazy token store를 조립하고
`AppState::native_provisioning`에 주입한다. 정상 startup은 identity record와 file lock만 준비하며 OS
credential을 읽거나 생성하지 않는다. `AppState`와 Debug 출력에는 `VaultId`, non-secret token
locator와 redacted lazy 상태만 노출된다. 이후 API adapter는 client가 보낸 Vault ID를 받지 않고 이
서버 선택 identity만 사용해야 한다.

identity/state root가 손상되거나 플랫폼 credential adapter를 준비할 수 없으면 native provisioning만
`None`으로 비활성화한다. Markdown 원본 기능과 재생성 가능한 검색 projection의 기존 degraded startup
정책은 유지한다. 이 상태에서는 key 작업 endpoint가 service unavailable로 fail-closed해야 하며
startup이 token이나 Vault key를 자동 생성해서는 안 된다.

`NativeProvisioningRuntime`은 token source의 blocking read를 최대 2개 permit의
`BoundedBlockingExecutor`에서 수행한다. permit은 blocking closure가 소유하므로 async request가
취소되어도 실제 OS 작업이 끝나기 전에 슬롯이 반환되지 않는다. token은 정확히 32-byte
`Zeroizing` 값만 받고, 성공적으로 읽은 뒤 challenge authenticator를 process 수명 동안 `OnceCell`에
한 번만 초기화한다. token source 오류는 cache하지 않으므로 trusted bootstrap이 나중에 완료되면
재시도할 수 있다.

runtime은 active `VaultId`에 생성 시점부터 결합된다. challenge 발급 caller는 action과 purpose만
선택하며 `VaultId`를 전달할 수 없다. 기본 challenge TTL은 2분, outstanding capacity는 32개다.
runtime은 token이 없을 때 생성하지 않고 인증 실패로 종료하므로 unauthenticated HTTP 요청이
credential 생성을 유발할 수 없다. challenge 발급·소비와 token source 오류는 secret/platform
세부정보를 public error 문자열에 포함하지 않는다.

Challenge registry는 장기 token authenticator와 분리한다. Trusted token caller와 검증된 native
browser session은 동일한 bounded registry를 사용하지만, registry issue/consume은 crate 내부 adapter만
호출할 수 있다. Browser session 경로는 `AuthenticatedLocalSession` capability의 `VaultId`를 runtime
identity와 다시 비교하고 장기 token을 읽지 않는다.

Trusted native bootstrap은 `knowledgeos-backend bootstrap-local-auth`라는 별도 실행 mode로만
진입한다. exact command 외의 인자와 추가 인자를 모두 거부하므로 장기 token을 command line으로 받을
경로가 없다. active Vault identity와 `LocalProvisioningTokenStore`를 조립한 뒤 create-only
`ensure_initialized`를 bounded blocking worker에서 실행하며, application service는 token 대신
non-secret `VaultId` receipt만 반환한다. 완료 log에도 token, locator, platform error chain을 기록하지
않는다. 일반 server mode는 기존대로 credential을 생성하지 않는다.

Browser/PWA에는 이 장기 token을 전달하지 않는다. `LocalSessionHandoff`는 다음 두 authority를 타입으로
분리한다.

- `TrustedLocalSessionHandoffIssuer`: native launcher 또는 보호된 local IPC adapter만 소유하며 짧은
  수명의 one-time handoff를 발급한다.
- `LocalSessionGateway`: HTTP adapter가 handoff를 한 번 소비해 별도 session bearer로 교환하고,
  server-side session을 인증·폐기한다. 이 facade에는 handoff 발급 기능이 없다.

handoff와 session은 서로 다른 32-byte CSPRNG secret이며 각각 domain-separated SHA-256 digest만 bounded
in-memory registry에 보관한다. raw secret 타입은 `Debug`, `Clone`, serialization을 구현하지 않고
`Zeroizing`으로 소유권을 전달한다. handoff는 성공·만료 검증 실패 후 모두 재사용할 수 없고, session은
process 재시작·만료·logout 시 무효화된다. 모든 capability는 server가 선택한 active `VaultId`에
귀속된다.

향후 transport adapter는 다음을 강제해야 한다.

1. Handoff 발급은 filesystem socket/Windows named pipe 등 peer identity와 file ACL을 검증할 수 있는
   local IPC에서만 허용한다. TCP loopback만으로 trusted caller를 판단하지 않는다.
2. Native launcher가 browser를 열 때 handoff는 query가 아니라 URL fragment로 전달하고, UI는 즉시
   `history.replaceState`로 제거한 후 동일 origin POST body에서 한 번만 교환한다. access log,
   `Referer`, browser history, clipboard와 `localStorage`에 남기지 않는다.
3. 교환 결과 session은 host-only `HttpOnly`, `SameSite=Strict`, 제한된 `Path`, 짧은 `Max-Age` cookie로
   전달한다. HTTPS/PWA 배포에서는 `Secure`를 강제하고 state-changing endpoint는 `Origin` 검증을
   추가한다.
4. 기본 조립값은 handoff TTL 30초·pending 8개, session TTL 15분·active 8개로 시작하고 운영 telemetry
   근거가 있을 때만 확장한다. raw secret 또는 digest를 log/metric label에 기록하지 않는다.

`NativeProvisioningResources`는 이 pair를 active `VaultId`에 결합한다. Public accessor는 handoff
발급 기능이 없는 `LocalSessionGateway`만 반환하고 issuer는 private IPC adapter가 내부에서만
소유한다. 기본값은 handoff TTL 30초·pending 8개, session TTL 15분·active 8개다.

Unix 계열 adapter는 canonical state root 아래 `native-ipc/session-handoff.sock`을 create-only로
bind한다. `native-ipc/`는 mode `0700`, socket은 `0600`을 강제하고 두 filesystem object의 owner가
같은지 확인한다. 연결 수락 후 Tokio `peer_cred()`의 UID가 socket owner와 일치해야만 issuer를
호출한다. 따라서 Linux/macOS에서는 동일 OS 사용자가, Android에서는 동일 app sandbox UID가 trust
boundary다. 동일 desktop 사용자 계정 안의 악성 process까지 구분하려면 macOS code-signing audit
token이나 Linux portal 같은 추가 platform authority가 필요하며 현재 범위에는 포함하지 않는다.

IPC wire format은 `version(1) || handoff(32) || expires_at_unix_seconds_be(8)`의 고정 41-byte frame이다.
JSON/hex `String`을 만들지 않고 frame 자체도 `Zeroizing`으로 관리한다. Server가 생성한 socket의
device/inode를 기억해 정상 drop 시 같은 socket일 때만 제거하며, 기존 endpoint는 다른 process나
symlink를 오인해 삭제하지 않도록 stale이어도 자동 제거하지 않는다.

Unix production server는 IPC accept loop와 HTTP server가 하나의 shutdown watch를 공유한다. IPC bind가
실패하면 Markdown server는 계속 실행하지만 `AppState::native_provisioning`을 `None`으로 바꿔 session
endpoint가 `503`으로 fail-closed하게 한다. 개별 unauthorized peer, handoff capacity, client write
실패는 secret·UID 없이 redacted warning만 남기고 다음 연결을 처리한다. Listener accept 또는 system
clock 실패만 daemon을 종료하며 정상 shutdown은 생성한 socket을 inode 검증 후 제거한다.

`POST /api/native/session/exchange`는 request `Origin`이 configured exact trusted origin과 일치하고 JSON
body의 handoff가 정확히 64 lowercase hex character일 때만 gateway를 호출한다. Origin 실패는 handoff를
소비하지 않으며 성공·만료·잘못된 handoff는 모두 single-use/generic `401` 계약을 따른다. Session
bearer는 response body에 포함하지 않고 `knowledgeos_local_session` host-only cookie에만 기록한다.
Cookie는 `HttpOnly; SameSite=Strict; Path=/api/native; Max-Age=900`이며 HTTPS trusted origin에는
`Secure`를 추가한다. Response는 `204`와 `Cache-Control: no-store, private`만 반환한다.

`AuthenticatedLocalSession` HTTP extractor는 protected native endpoint마다 exact `Origin`을 다시
검증하고 `Cookie`에서 중복되지 않은 lowercase 32-byte session bearer 하나만 받는다. Server-side
registry 인증에 성공한 뒤에만 request-scoped capability를 만들며 missing, malformed, expired session은
동일한 `401`로 처리한다.

`POST /api/native/provisioning/challenges`는 이 capability와 strict JSON `action`/`purpose`만 받아 active
Vault에 묶인 confirmation challenge를 발급한다. 장기 token과 caller-supplied `VaultId`는 받지 않으며
response는 non-secret challenge ID, exact confirmation phrase, expiry와 `Cache-Control: no-store,
private`만 포함한다. Confirmation consume endpoint는 approval을 버리지 않도록 lifecycle operation과
한 요청 안에서 결합할 때 추가한다.

`POST /api/native/provisioning/execute`는 같은 session/Origin 경계를 다시
검증하고 exact confirmation을 consume-before-verify 정책으로 단 한 번 소비한다. 생성된
`ExplicitKeyProvisioningApproval`은 response나 다른 registry에 저장하지 않고 즉시 bounded blocking
`NativeKeyLifecycleRuntime`으로 이동해 `KeyLifecycleService::provision/rotate`가 소유권을 소비한다.
SQLite metadata와 OS keyring 작업은 async runtime thread에서 직접 실행하지 않으며 기본 동시성은 2다.

정상 완료는 non-secret key ID, purpose, pointer generation을 `200`과 `no-store`로 반환한다. Rotation의
active pointer publish 뒤 이전 key retirement만 실패한 `RotationCommitted` 상태는 재시도하면 추가
rotation이 발생하므로 실패로 숨기지 않고 `202`, `retirement_pending=true`, 이전 key ID를 반환한다.
그 밖의 secure create/read-back/metadata publish 실패와 blocking task 결과 불명확 상태는
`key_operation_review_required`로 반환하며 lifecycle metadata를 점검하기 전 자동 재시도하지 않는다.
Client disconnect로 response를 받지 못해도 blocking 작업은 계속될 수 있으므로 향후 status endpoint가
복구 기준이 된다.

Challenge ID는 URL path/query가 아니라 strict JSON body에서만 받는다. Reverse proxy access log와
browser history에 one-time locator가 남지 않게 하기 위한 정책이다.

`GET /api/native/provisioning/status`는 같은 cookie session과 exact Origin을 요구하며 key material이나
OS credential을 읽지 않는다. `KeyMetadataStore`가 process lifecycle lock과 하나의 SQLite read
snapshot 안에서 Vault metadata와 두 purpose의 active pointer를 읽고 검증하며, bounded blocking
worker가 다음 상태를 반환한다.

- `uninitialized`: active pointer와 review item이 없음
- `ready`: active pointer가 있고 실제 이상 metadata가 없음
- `review_required`: publish되지 않은 `Provisioning`, pointer 밖에 남은 `Active`, `Lost`가 있음
- `retiring_keys`: 정상 rotation 이후 재암호화·참조 제거를 기다리는 `Retiring` key 목록이며 그 자체는
  review failure가 아님

응답은 `metadata_scope=tracked_metadata_only`, `untracked_secure_keys_detectable=false`를 명시한다. Secure
create/read-back 뒤 metadata insert 전에 실패하면 keyring adapter가 전체 locator를 열거할 수 없어 status로
사후 발견할 수 없다. 해당 오류 response에는 non-secret `review_key_id`와 `secure_create`,
`secure_read_back`, `metadata_insert`, `active_publish` 같은 실패 stage를 포함한다. Response까지 유실되는
경우를 복구하려면 secure create 전에 durable operation journal을 기록하는 다음 단계가 필요하다.

Loopback bind의 기본 trusted origin은 해당 `http://<bind-address>`다. Non-loopback bind는 exact
`KNOWLEDGEOS_TRUSTED_ORIGIN`을 반드시 지정해야 한다. HTTPS 또는 container port가 host loopback에만
publish되는 명시적 loopback HTTP origin이 아니면 startup을 거부한다. 이 정책은 평문 LAN cookie와
임의 `Origin` 허용을 방지한다.

Native browser launch와 URL fragment 제거 frontend는 아직 연결하지 않았다. Windows는 named pipe
DACL과 client token 검증 adapter가 필요하고, Android는 IPC와 별도로 Android Keystore credential
adapter가 필요하다.
macOS도 Unix IPC layer는 재사용하지만 현재 `GuardedOsSecretStore`가 macOS를 지원하지 않으므로
Keychain adapter가 추가되기 전에는 전체 native provisioning resource가 활성화되지 않는다.

backend의 Rust 1.85 MSRV를 유지하기 위해 `keyring`은 `3.6.3`으로 고정한다. 4.x 계열 전환은
backend MSRV를 1.88 이상으로 올리는 별도 dependency upgrade에서 검토한다.

- service: `io.knowledgeos.secure-vault`
- account: `<vault-namespace>:<key-id>`
- key: 정확히 32-byte
- 메모리 반환: `Zeroizing<[u8; 32]>`
- 오류: missing, locked/denied, ambiguous, invalid locator, invalid length, platform failure

Vault namespace와 key ID는 ASCII letter, digit, `.`, `_`, `-`만 허용한다. namespace는 path가
아니라 rename과 이동 뒤에도 유지되는 stable identifier여야 한다.

OS keyring 호출은 blocking I/O다. 이후 API에 연결할 때 async request executor에서 직접
호출하지 않고 blocking worker와 bounded concurrency를 사용한다.

## key 용도 분리

현재 key는 재생성 가능한 `object-index.sqlite` payload 보호에만 사용한다. 같은 key를 원본
media, manifest, device sync 또는 recovery package에 재사용하지 않는다.

향후 원본 보호는 다음 hierarchy를 사용한다.

```text
OS / external secure store
└── Vault KEK
    ├── wrapped object DEK
    ├── wrapped media DEK
    └── wrapped index key
```

OS key loss가 모든 원본 손실로 바로 이어지지 않도록, export 가능한 평문 key가 아니라 사용자
승인으로 생성한 encrypted recovery package를 별도로 설계한다.

## lifecycle 상태

non-secret metadata에는 key material 대신 다음 상태만 기록한다.

```text
Provisioning -> Active -> Retiring -> Retired
                    |                    |
                    +------ Lost --------+
```

- `Provisioning`: secure store에는 생성됐지만 active pointer가 publish되지 않은 상태
- `Active`: 새 ciphertext를 seal하는 현재 key
- `Retiring`: 기존 ciphertext read만 허용하고 새 write에는 사용하지 않는 key
- `Retired`: 참조 ciphertext가 없고 recovery 확인이 끝난 key
- `Lost`: metadata는 있으나 secure store와 recovery package 어디에서도 찾을 수 없는 key

정상 전이는 `Provisioning -> Active -> Retiring -> Retired` 순서만 허용한다. key를 사용할 수
없음이 확인되면 어느 non-lost 상태에서든 `Lost`로 전환할 수 있고, `Lost`에서는 복구 전이를
자동 수행하지 않는다. 복구는 기존 key 상태를 되돌리는 방식이 아니라 별도 승인 workflow로
설계한다.

`MissingKey`를 감지해도 같은 ID로 key를 자동 재생성하지 않는다. 기존 ciphertext를 영구적으로
복호화할 수 없게 만들 수 있기 때문이다.

## crash-safe operation

### 최초 provision

1. stable `VaultId`와 새 key ID를 생성한다.
2. CSPRNG로 32-byte key를 만든다.
3. secure store 외부 효과 전에 non-secret operation을 `planned`로 durable 기록한다.
4. OS secure store에 create-only로 기록하고 journal을 `secure_created`로 전진시킨다.
5. 같은 key를 다시 읽어 길이와 identity를 확인하고 `verified`로 전진시킨다.
6. metadata insert와 active pointer publish 뒤 각각 `metadata_inserted`, `active_published`를 기록한다.
7. 최초 provision 또는 기존 key retirement가 끝난 뒤 `completed`로 종료한다.

Journal 전이는 인접 단계 compare-and-swap만 허용한다. 중간 실패 시 status는 journal과 metadata/pointer
snapshot을 교차 확인해 `secure_state_unknown`, `publish_incomplete`,
`committed_needs_journal_repair`로 분류한다. Secure store를 열거하거나 credential prompt를 발생시키지
않으므로 `secure_state_unknown`은 실제 key 존재 여부를 단정하지 않는다. 어떤 상태에서도 key를 자동
삭제하거나 같은 ID로 재생성하지 않는다.

`key-metadata.sqlite` schema v5가 journal stage와 terminal outcome을 함께 보관한다. `succeeded`는
`completed` stage와 결합하고, `abandoned_present`·`abandoned_missing`·`abandoned_cleaned`는 중단
stage를 보존한다. 기존 v1 metadata와 v2/v3/v4 journal은 transaction migration으로 그대로 보존하며,
schema 손상이나 지원하지 않는
version은 계속 fail-closed한다.

### rotation

1. 기존 `Active` key를 유지한 채 새 key를 provision한다.
2. active pointer를 compare-and-swap으로 새 key로 바꾼다.
3. 재생성 가능한 index를 새 key로 rebuild한다.
4. 기존 key 참조가 0인지 검증한다.
5. recovery drill 뒤 기존 key를 `Retired`로 전환한다.

OS secure store 삭제는 별도의 사용자 승인 작업이다. rotation 성공만으로 기존 key를 자동
삭제하지 않는다.

## 다음 구현 단위

1. 완료: path와 분리된 UUIDv7 `VaultId`, `KeyId`와 pure lifecycle domain contract
2. 완료: key metadata와 active pointer를 원자적으로 관리하는 SQLite non-secret metadata store
3. 완료: fake secure store를 사용하는 create-only provision과 compare-and-swap rotation service
4. 완료: read-back/insert/publish/retirement fault injection과 concurrent rotation test
5. 완료: OS CSPRNG와 single-use 명시 승인 capability
6. 완료: canonical state root file lock 기반 cross-process guarded native secure store adapter
7. 완료: authenticated bounded one-time challenge application service와 OS CSPRNG adapter
8. 완료: canonical Vault binding을 검증하는 durable active Vault identity store
9. 완료: 별도 OS credential namespace의 create-only local authentication token bootstrap
10. 완료: active identity와 lazy token store를 별도 composition root에서 `AppState`에 조립
11. 완료: bounded blocking worker 기반 lazy local token authentication runtime
12. 완료: token을 출력하지 않는 trusted local bootstrap command와 bounded session handoff contract
13. 완료: native session pair composition과 Unix private socket/peer UID handoff primitive
14. 완료: IPC accept lifecycle과 same-origin handoff exchange/HttpOnly cookie 조립
15. 완료: cookie session authentication과 local-only challenge issue API 조립
16. 완료: challenge consume과 `KeyLifecycleService` 실행을 한 요청에 원자적으로 연결
17. 완료: authenticated non-secret lifecycle status/readiness API와 review key receipt
18. 완료: secure create 이전 durable operation journal과 interrupted operation status reconciliation
19. 완료: exact-key secure probe와 명시 승인 기반 committed journal/metadata reconciliation
20. 완료: present-but-unpublished operation의 별도 resume/abandon 결정과 terminal outcome 모델
21. 완료: `abandoned_present` exact secure orphan의 별도 delete 승인과 crash-safe audit 전이
22. 완료: append-only terminal audit event와 authenticated cursor export
23. 다음: 명시적 archival manifest와 export 무결성 검증 정책
22. 이후: Windows named pipe·Android Keystore adapter와 authenticated lifecycle 연결

## 중간 리팩터링 점검

- 완료: OS credential storage core와 Vault encryption key application adapter의 책임 분리
- 유지: public `SecureKeyStore` contract, service namespace, account locator, error 동작
- 후속: 여러 SQLite/identity adapter에 반복된 state-root·symlink·private-file guard 공통화
- 완료: active identity와 token store composition root를 `AppState` 구현에서 분리
- 완료: challenge service와 bounded blocking runtime을 composition root에 추가
- 완료: 명시적 trusted command만 credential bootstrap을 실행하고 secret 없는 receipt를 반환
- 완료: native issuer와 HTTP gateway 권한을 분리한 one-time session handoff application contract
- 완료: Unix private directory/socket permission, owner/peer UID와 fixed binary frame adapter
- 완료: Unix accept/shutdown daemon과 exact-origin handoff exchange/HttpOnly session cookie
- 완료: token authenticator와 registry 분리, cookie extractor와 session 기반 challenge issue API
- 완료: bounded lifecycle runtime과 session challenge consume/execute API, committed rotation receipt
- 완료: metadata-only lifecycle readiness, 정상 retiring/review-required 분리, review key error details
- 완료: v1→v2 무손실 migration, 인접 journal stage CAS, metadata/pointer 교차 관찰 status
- 완료: `RECONCILE <VaultId> <KeyId>` exact confirmation, exact locator probe, committed operation의
  transactional journal 완료와 rotation previous key `Retiring` 전환
- 유지: action과 관찰 상태가 맞지 않거나 resume 대상 key가 missing이면 mutation 없이 review 반환
- 완료: schema v5 `succeeded/abandoned_present/abandoned_missing/abandoned_cleaned`,
  v1~v4→v5 무손실 migration,
  `RESUME`/`ABANDON` exact confirmation과 최근 terminal operation status
- 제한: resume은 exact key가 present이고 pointer CAS가 여전히 유효할 때만 SQLite transaction으로
  publish하며, abandon은 target metadata/pointer가 없을 때만 journal을 종료하고 secure key는 보존
- 완료: exact `DELETE-ORPHAN` 승인, metadata/pointer 재검증, serialized secure delete와 삭제 후 부재
  검증. Delete 이후 journal write 전 중단은 `AlreadyMissing` 재시도로 `abandoned_cleaned`에 수렴
- 정책: terminal journal과 audit event는 자동 prune하지 않고 무기한 보존한다. Status의 최근 32개는 조회 한도이며
  durable retention 한도가 아니다.
- 완료: journal row 갱신과 분리된 append-only audit event. Migration snapshot과 v5 native record의
  provenance를 구분하고 authenticated `GET /api/native/provisioning/audit`에서 Vault-scoped stable
  sequence cursor로 최대 100개씩 export
- 정책: export API는 read-only이며 archival/delete 권한을 포함하지 않는다. 서명 또는 hash manifest가
  없는 파일 export를 durable archival 근거로 사용하지 않는다.
- 제외: 자동 recovery mutation, HTTP-triggered credential 생성, native browser launch, Windows named
  pipe, Android Keystore/Keychain, Vault rebind, key provisioning 동작 변경

Android Web Crypto, Docker unseal, recovery package와 원본 media envelope encryption은 위
lifecycle contract가 통과한 뒤 각각 독립된 구현 단위로 진행한다.
