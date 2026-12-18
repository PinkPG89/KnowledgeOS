# Secure RAG와 Knowledge Object 접근 경계

- 상태: Accepted for next implementation phase
- 작성일: 2026-08-04
- 범위: Secure-first Inbox, Portable/Secure Vault, local RAG와 remote AI egress

Portable Vault의 오프라인 사본을 허용하는 Local-first 확장 및 Secure Vault의 다중 기기 복제 보류 조건은 [아키텍처](architecture.md#권한-및-ai)와 [동기화 계약](data-model.md#권한과-오프라인-보관)을 따른다.

## 결론

KnowledgeOS는 원본 저장 형식과 AI 입력 형식을 분리한다. RAG는 평문 파일을 직접
공유하는 기능이 아니라, 사용자의 권한 안에서 필요한 근거만 검색·복호화·조립하는
retrieval runtime이다.

```text
Human / Local Agent / Remote AI
              |
              v
      Governed Retrieval Broker
       |  auth + policy + audit
       v
  local index -> selective decrypt -> context policy
       |                                  |
       +------------ local model ---------+
                                          |
                                  approved cloud egress
```

## 보안 모드

### Portable Vault

일반 지식과 호환성이 중요한 객체를 대상으로 한다.

- Markdown과 object bundle을 filesystem에서 직접 읽을 수 있다.
- local Agent, Git, CLI와 직접 호환한다.
- OS 전체 디스크 암호화와 filesystem permission을 기본 전제로 한다.
- remote AI 전송은 별도의 egress policy를 통과해야 한다.

### Secure Vault

개인정보, 고객 자료, 보안 연구, 음성 원본처럼 기밀성이 높은 객체를 대상으로 한다.

- 원본·manifest·민감 metadata를 암호화 저장한다.
- key는 OS secure storage 또는 검증된 key-management 경계에 둔다.
- local Agent도 raw filesystem이 아니라 인증된 broker/API를 사용한다.
- 사용자의 unlock session에서 필요한 데이터만 메모리로 복호화한다.
- cloud model과 remote embedding은 기본 거부하고 명시적 승인 후 허용한다.

Secure Vault의 암호화 구현은 직접 만든 crypto가 아니라 검증된 library와 OS key store를
사용한다. key backup, rotation, loss recovery 없이는 Secure Vault를 완료로 간주하지
않는다.

## 원본과 표현의 분리

Markdown은 필수가 아니라 사람이 읽고 편집할 수 있는 projection이다.

```text
Secure Knowledge Object
├── encrypted original media
├── encrypted object metadata
├── structured transcript / observation
├── optional note.md
├── sanitized AI projection
└── provenance and policy history
```

원본을 자동 삭제하거나 덮어쓰지 않는다. 민감정보가 발견되면 원본은 보존하고 masking,
sanitized projection, context exclusion 중 하나를 별도로 생성한다.

## RAG 처리 순서

1. 사용자를 인증하고 Vault와 object scope를 결정한다.
2. 질문을 local retrieval 대상으로 분류한다.
3. 로컬 FTS, metadata, embedding index에서 후보를 고른다.
4. 필요한 object·artifact·transcript segment만 복호화한다.
5. 원본 권한, 민감도, AI 전송 정책을 적용한다.
6. local model에는 허용된 원문 context를 전달한다.
7. remote model에는 승인된 최소 context와 필요한 sanitized projection만 전달한다.
8. 사용한 evidence, policy decision, model destination을 audit한다.

암호화된 ciphertext를 직접 embedding하거나 검색하지 않는다. index도 의미 정보를 담을 수
있으므로 Secure Vault에서는 local-only 또는 보호된 index로 취급한다.

## 현재 crypto boundary

현재 구현은 저장 경계와 key-management 경계를 분리한다.

- `AeadPayloadCodec`은 검증된 `XChaCha20-Poly1305`로 primary evidence와 masked projection을
  별도 envelope로 seal/decode한다.
- nonce는 seal마다 새로 생성하고, key ID·evidence ID·object ID·relevance·projection 목적을
  associated data로 인증한다. ciphertext와 row metadata를 바꿔 끼우면 복호화가 실패한다.
- `ProtectedKeyProvider`는 key material을 메모리에서 `Zeroizing<[u8; 32]>`로 전달하는 port다.
  key를 파일이나 환경 변수에서 읽는 구현은 허용하지 않는다.
- `OsKeyringProvider`는 native backend host에서 Windows Credential Manager 또는 Linux Secret
  Service의 binary secret을 read-only로 가져온다. Vault namespace와 key ID를 분리하고 정확히
  32-byte인 key만 허용하며 platform 원문 오류나 key material을 외부 오류에 포함하지 않는다.
- Android PWA는 Rust backend process가 아니므로 Android Keystore adapter를 직접 사용할 수
  없다. offline capture 보호는 non-extractable Web Crypto `CryptoKey`와 IndexedDB를 사용하는
  별도 frontend 경계로 구현한다. native wrapper를 도입할 때만 Android Keystore를 재검토한다.
- Docker/headless Linux에서는 desktop Secret Service session을 전제할 수 없다. 별도 unseal 또는
  external secret provider가 정해지기 전에는 Secure Vault를 fail closed로 비활성화한다.
- stable Vault identity, unlock session, key provisioning, backup·rotation·loss recovery가 아직
  구현되지 않았으므로 이 단계만으로 Secure Vault 완료로 판정하지 않는다.

## Sensitivity와 정책

민감도 탐지는 저장 직후, 외부 전송 직전, 정기 정밀 검사에서 수행한다.

| 분류 | 기본 정책 |
|---|---|
| credential / private key | 외부 전송 차단, secret manager 이동 승인 요청 |
| PII | remote context masking, 원문 수정은 승인 필요 |
| confidential | local-only, 공유와 remote AI는 승인 필요 |
| normal | 일반 local RAG, 사용자가 허용한 경우 remote RAG |

탐지 결과에는 실제 secret을 반복 저장하지 않는다. 종류, 위치, confidence, detector
version과 복구 불가능한 fingerprint만 보존한다.

## 사용성 원칙

- 사용자는 생각나는 대로 Secure Inbox에 기록할 수 있다.
- 모든 저장마다 modal을 띄우지 않는다.
- 위험한 외부 전송·공유 시점에만 차단 또는 승인 요청을 표시한다.
- 정기 작업은 Review Queue에서 분류·중복·요약·이동 후보를 제안한다.
- 자동으로 허용하는 작업은 tag, 분류, masking preview처럼 되돌릴 수 있는 작업으로 제한한다.
- 원본 삭제, 병합, 이동, 민감도 하향, cloud 전송은 승인 없이는 수행하지 않는다.

## Subscription 경계

기본 보호를 구독에 종속하지 않는다.

- 기본: local credential scan, egress block, masking, review queue, audit history
- 구독: multimodal 정밀 탐지, 주기적 semantic cleanup, 고급 local model, 선택적 cloud
  model, multi-device encrypted policy sync

구독이 만료되어도 원본 보호와 외부 전송 차단은 유지되어야 한다.

## 구현 순서

1. `SensitivityFinding`, `PolicyDecision`, `ReviewItem` pure domain contract
2. local-only fake detector와 deterministic policy engine
3. retrieval request/context/evidence contract
4. Secure Inbox와 Portable/Secure Vault boundary
5. local protected index, AEAD envelope와 selective decrypt adapter
6. native host read-only OS secure key provider
7. Vault identity와 provision/unlock/rotation/recovery lifecycle
8. Android PWA Web Crypto capture boundary
9. AI egress gateway와 approval flow
10. 주기적 cleanup worker와 subscription capability

이 단계 전에는 source reconciliation이나 remote ChatGPT/MCP route를 제품 기본 경로로
연결하지 않는다. 기존 legacy Markdown API는 compatibility boundary로 유지한다.

상세 key 상태와 장애 규칙은 [Secure Key Lifecycle Plan](secure-key-lifecycle-plan.md)을 따른다.
