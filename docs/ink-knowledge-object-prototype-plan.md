# Ink Knowledge Object 최소 수직 프로토타입

- 상태: Ink 수직 프로토타입 계약 및 구현 이력
- 후속 양방향 오프라인 동기화: [데이터 모델](data-model.md), [로드맵](roadmap.md)
- 작성일: 2026-08-15
- 선행 문서: [Knowledge Object 전환 분석](knowledge-object-transition-analysis.md),
  [Voice Knowledge Object 최소 수직 프로토타입](voice-knowledge-object-prototype-plan.md),
  [Secure RAG와 Knowledge Object 접근 경계](secure-rag-architecture-decision.md)

## 결론

KnowledgeOS는 삼성 노트 수준의 일상 필기 경험을 제품 목표로 둔다. 이 프로토타입에서는
Android의 low-latency ink runtime으로 필기를 수집하고, 원본 stroke, 음성 timeline,
공간 evidence, AI provenance를 하나의 Knowledge Object로 연결한다. 전체 제품의 품질 기준은
[제품 재설계](product-redesign.md#품질-검증)를 따른다.

첫 제품 검증 흐름은 다음으로 제한한다.

```text
S펜으로 아키텍처 작성 + 선택적 음성 설명
  → Ink Object 원본을 local에 안전하게 commit
  → 원본 stroke와 audio를 backend에 idempotent publish
  → local render/OCR/diagram projection
  → 사용자가 그림 영역을 선택해 질문
  → AI가 정확한 영역과 음성 구간을 evidence로 인용
  → ADR·작업 목록 초안을 생성
  → 사용자 승인 후 durable artifact로 채택
```

첫 프로토타입은 한 장의 필기에서 `생각 → 근거 기반 검토 → 결정 → 실행 이력`을 연결하고
Galaxy Tab에서 필기 반응과 저장 복구를 측정한다.

## 검증할 제품 가설

1. 사용자는 아키텍처 sketch를 단순 페이지가 아니라 검토 가능한 지식 객체로 이해한다.
2. AI 답변이 OCR text만 인용하는 것보다 원본 그림 영역과 음성 시점을 함께 인용할 때
   신뢰성과 수정 가능성이 높아진다.
3. AI가 만든 ADR와 작업 목록을 원본 sketch까지 역추적할 수 있으면 일반 필기 앱과 다른
   반복 사용 가치가 생긴다.
4. 원본 전체가 아니라 선택된 영역만 local render해 AI에 전달하면 privacy와 context
   효율을 함께 개선할 수 있다.
5. native Android capture와 Rust object core·React desktop workspace를 결합해도
   두 번째 독립 제품을 만들지 않고 유지할 수 있다.

## 범위

### 포함

- Android tablet의 S펜·일반 stylus·touch 입력
- pen, highlighter, whole-stroke eraser, lasso move/resize, pan/zoom
- pressure, tilt, orientation과 monotonic sample time 보존
- 하나의 무한 canvas가 아닌 크기가 정해진 단일 architecture canvas
- 선택적 audio 동시 녹음과 공통 capture timeline
- original ink/audio의 offline commit과 resumable upload
- deterministic preview와 region crop
- local OCR와 기본 shape/connector projection adapter
- rectangle 또는 selected stroke 집합 기반 spatial evidence
- region evidence를 사용하는 질문과 답변
- ADR·작업 목록 초안, provenance와 명시적 채택

### 제외

- Samsung Notes·Goodnotes 수준의 brush/texture/template/PDF 기능 parity
- partial-stroke/pixel eraser와 custom texture brush
- handwriting recognition model 자체 개발
- 실시간 collaborative canvas
- multi-page notebook, animation과 video
- cloud-only OCR·diagram 분석을 기본 경로로 사용
- AI가 승인 없이 repository 문서나 code를 수정하는 기능
- 완전한 Android↔desktop 양방향 editing sync

## Android 기술 경계

Android capture는 Kotlin과 Jetpack Compose 기반 native feature로 구현한다. Jetpack
`Ink API 1.0.0`을 고정해 low-latency authoring, motion prediction, pressure/tilt 입력과
rendering을 사용한다. alpha API는 prototype 기본 dependency로 사용하지 않는다.

- [Jetpack Ink API 개요](https://developer.android.com/develop/ui/compose/touch-input/stylus-input/about-ink-api)
- [Ink 1.0.0 release](https://developer.android.com/jetpack/androidx/releases/ink)
- [Stroke와 authoring module](https://developer.android.com/develop/ui/views/touch-and-input/stylus-input/ink-api-modules)

Jetpack의 gzip-compressed `ink.proto.CodedStrokeInputBatch` encode/decode는 Android adapter의
cache와 compatibility test에 사용할 수 있다. 그러나 이를 KnowledgeOS의 유일한 장기 원본
format으로 직접 노출하지 않는다. canvas, layer, brush, stroke identity와 audio timeline을
한 문서로 관리할 portable contract가 별도로 필요하기 때문이다.

PWA는 object 조회, 검색, Markdown 편집과 AI review UI에 계속 사용한다. premium stylus
capture만 native Android feature가 담당한다. WebView 안에서 pointer event만 수집하는
방식은 latency, palm rejection, offline file lifetime의 production 기준을 통과하기 어렵기
때문에 기본안에서 제외한다.

## 원본 Ink 문서 계약

prototype 원본은 KnowledgeOS가 소유하는 versioned JSON document다.

- media type: `application/vnd.knowledgeos.ink+json;version=1`
- 권장 확장자: `.kosink.json`
- 좌표 단위: signed integer micrometre(`um`), float 금지
- 시간 단위: capture 시작 기준 unsigned monotonic microsecond(`elapsed_us`)
- ID: document/layer/stroke에 lowercase UUIDv7
- 정렬: layer order, stroke order와 sample order를 명시적으로 보존
- 원본 JSON byte는 publish 후 immutable blob이며 편집 저장은 새 BlobId를 만든다.

fixed-point 좌표는 Android density, desktop scale과 JSON parser 차이 때문에 hash와 region
경계가 흔들리는 문제를 피한다. wall-clock time은 object manifest에 두고 stroke sample에는
monotonic elapsed time만 둔다.

```json
{
  "schema_version": 1,
  "document_id": "019c1234-0000-7000-8000-000000000001",
  "canvas": {
    "width_um": 420000,
    "height_um": 297000,
    "background": "#ffffffff"
  },
  "timeline": {
    "duration_us": 183400000,
    "clock": "capture_monotonic"
  },
  "layers": [
    {
      "layer_id": "019c1234-0001-7000-8000-000000000002",
      "name": "architecture",
      "visible": true,
      "locked": false,
      "strokes": [
        {
          "stroke_id": "019c1234-0002-7000-8000-000000000003",
          "tool": "pen",
          "brush": {
            "color": "#1f2937ff",
            "size_um": 700
          },
          "samples": [
            {
              "x_um": 12200,
              "y_um": 18400,
              "elapsed_us": 1420300,
              "pressure_milli": 612,
              "tilt_millirad": 180,
              "orientation_millirad": 1570
            }
          ]
        }
      ]
    }
  ]
}
```

### 필수 validation

- canvas dimension, layer/stroke/sample 수와 전체 byte에 상한을 둔다.
- 모든 ID는 document 안에서 유일해야 한다.
- sample은 stroke 안에서 `elapsed_us` 오름차순이어야 한다.
- 좌표는 허용된 canvas overscan 범위 안에 있어야 한다.
- `pressure_milli`는 `0..=1000`, 각도는 명시된 정규 범위를 강제한다.
- NaN/Infinity가 들어올 수 없도록 원본 schema에 float를 사용하지 않는다.
- 알 수 없는 major schema는 거부하고, minor extension은 namespaced field로만 허용한다.
- decoding, validation과 preview rendering은 입력 크기와 CPU budget을 적용한다.

JSON 크기가 실제 측정에서 upload·parse budget을 넘을 때만 같은 의미 모델의 protobuf
encoding을 schema version이 아닌 별도 media type으로 추가한다. prototype 전에 추측으로
두 format을 동시에 지원하지 않는다.

## Object manifest 확장

기존 identity, blob store와 atomic object publish를 그대로 사용하고 enum을 일반화한다.

```text
KnowledgeObjectType
├── VoiceNote                 # 기존 유지
└── InkNote                   # 추가

ArtifactRole
├── OriginalAudio             # 기존 유지, InkNote에서는 선택적
├── OriginalInk               # 추가, InkNote당 정확히 하나
├── AcceptedTranscript        # 기존 유지
├── AcceptedSummary           # 기존 유지
├── AcceptedArchitectureReview
├── AcceptedAdrDraft
└── AcceptedTaskDraft
```

- `InkNote`는 `OriginalInk + Original source_kind`를 정확히 하나 가져야 한다.
- audio가 있으면 원본 ink와 같은 capture session의 timeline mapping을 manifest extension에
  기록한다.
- 자동 preview, OCR, diagram graph와 AI review는 derived cache이며 manifest artifact가
  아니다.
- 사용자가 채택한 review/ADR/task만 새 durable blob, ArtifactId와 DerivationId로 승격한다.
- original ink를 편집할 때 기존 blob을 덮어쓰지 않고 새 original revision을 manifest CAS로
  publish한다. 이전 revision의 reachability와 보존 정책은 별도 history contract에서 다룬다.

## 원본·파생·채택 데이터

| 데이터 | 분류 | 장애 후 복구 |
|---|---|---|
| Ink document JSON | immutable original | backup/version history |
| 동시 녹음 audio | immutable original | backup/version history |
| object identity와 artifact membership | manifest original | backup/version history |
| SVG/PNG preview와 region crop | derived cache | ink에서 재생성 |
| OCR span과 confidence | derived cache | ink render에서 재생성 |
| shape/connector graph | derived cache | ink에서 재생성 |
| sensitivity finding | protected projection/운영 기록 | detector 재실행과 audit |
| 미채택 AI review/ADR/task | derived proposal | 재생성 가능 |
| 사용자가 채택한 review/ADR/task | durable accepted artifact | backup/version history |
| FTS/embedding/index row | projection | source와 derived artifact에서 rebuild |

## Spatial Evidence 계약

현재 `EvidenceLocation`의 byte/time range는 2D 필기 영역을 표현할 수 없다. 기존 variant를
변경하지 않고 다음 variant를 추가한다.

```text
ArtifactRegion {
  artifact_id,
  coordinate_space: DocumentMicrometre,
  x_um: i64,
  y_um: i64,
  width_um: u64,
  height_um: u64,
  stroke_ids: [StrokeId]       # 선택 사항, 정렬·중복 금지
}
```

- rectangle은 원본 artifact의 coordinate space에 고정한다.
- `stroke_ids`가 있으면 의미 선택의 권위값이고 rectangle은 빠른 표시와 crop 경계다.
- `stroke_ids`가 없으면 rectangle 전체가 evidence다.
- region evidence payload에는 OCR excerpt를 넣을 수 있지만 원본 위치를 OCR byte span으로
  대체하지 않는다.
- AI context assembler는 원본 전체가 아니라 검증된 region의 deterministic PNG/SVG와 허용된
  OCR/diagram projection만 조립한다.
- original revision이 바뀌면 이전 ArtifactId의 evidence를 새 artifact에 자동 재지정하지
  않는다. stale evidence를 명시하고 사용자가 재확인해야 한다.

Audio와 함께 인용할 때 하나의 location에 2D와 time을 억지로 결합하지 않는다. 같은 답변의
`ContextPack`에 `ArtifactRegion`과 기존 `ArtifactRange` evidence를 각각 넣고 provenance
relation이 둘을 같은 capture session으로 연결한다.

## Capture timeline

Ink와 audio는 같은 monotonic capture origin을 사용한다.

```text
capture session t0
├── stroke sample elapsed_us
└── audio artifact offset_us
```

- app background, pause/resume와 audio interruption은 timeline segment로 기록한다.
- wall clock 변경은 alignment에 영향을 주지 않는다.
- audio encoder delay를 측정할 수 없으면 `uncertainty_us`를 함께 기록하고 정확한 sample
  alignment를 주장하지 않는다.
- 사용자가 영역을 선택하면 stroke의 최소/최대 elapsed time으로 관련 audio 후보 구간을
  제안하되 자동 확정하지 않는다.

## AI와 보안 경계

- OCR, preview와 기본 diagram projection은 local adapter를 우선한다.
- sensitivity detector는 OCR text뿐 아니라 object title, user note와 accepted artifact에도
  적용한다.
- credential/private key finding이 있는 region은 remote AI 전송을 차단한다.
- remote model에는 whole-canvas original 대신 승인된 region render와 sanitized text만
  전달한다.
- local model도 Secure Vault에서는 Governed Retrieval Broker와 unlock session을 통과한다.
- model/provider, input evidence IDs, policy decision, output hash와 user acceptance를
  provenance에 기록한다.
- AI가 만든 ADR/task는 초안이다. repository write는 별도 controlled-write 승인 없이는
  실행하지 않는다.

## 최소 API 경계

기존 upload/object API를 재사용하고 ink-specific finalize와 region render만 추가한다.

| Method | Path | 목적 |
|---|---|---|
| `POST` | `/uploads` | ink/audio resumable upload 생성 |
| `POST` | `/objects/ink` | original ink와 선택적 audio로 idempotent finalize |
| `GET` | `/objects/{object_id}` | manifest projection과 processing 상태 |
| `GET` | `/objects/{object_id}/artifacts/{artifact_id}` | original/accepted artifact stream |
| `POST` | `/objects/{object_id}/ink/regions/render` | bounded region의 deterministic local render |
| `POST` | `/retrieval/query` | region/time evidence가 포함된 governed query |
| `POST` | `/objects/{object_id}/proposals/{proposal_id}/accept` | 승인된 결과 durable 승격 |

render endpoint는 arbitrary output size, scale과 path를 받지 않는다. source ArtifactId,
bounded region, 정해진 목적(`preview`, `ai_context`)과 서버 제한 안의 pixel size만 받는다.

## 단계별 구현

### I00 — Contract fixture

- 상태: Rust source contract와 Kotlin/JVM cross-runtime fixture 완료, Galaxy 입력 연동은 I02에서 검증
- 완료: JSON Schema, valid/invalid fixture와 Rust strict decode/round-trip
- 완료: fixed-point coordinate, UUIDv7 uniqueness, sample ordering과 resource limit test
- 완료: Kotlin encoder가 기존 valid fixture와 같은 JSON 값을 생성하고 Rust decoder가 두 문서를 같은 Ink 문서로 복원
- 완료 기준: native UI 없이 Kotlin encode와 Rust decode 결과가 동일한 원본 의미를 가짐

[Kotlin 모듈](../apps/galaxy/ink-contract/)의 fixture 비교는 JDK 17 환경에서 `gradle -p apps/galaxy/ink-contract verifyInkFixture`로 실행한다. Mac mini(macOS arm64)에서는 Gradle 시작 시 소켓이 차단되어 Kotlin 컴파일러를 직접 실행했다. Rust는 전체 백엔드의 고정 의존성 중 `chacha20poly1305`가 캐시에 없어, 기존 `ink_document.rs`, 식별자 모듈 및 계약 테스트를 캐시된 의존성으로 격리 실행했다.

### I01 — Pure domain generalization

- `InkNote`, `OriginalInk`와 accepted artifact role 추가
- Voice Object invariant 회귀 test 유지
- `StrokeId`, `ArtifactRegion`과 serialization validation 추가
- 완료 기준: 기존 Voice manifest와 retrieval fixture byte contract가 유지됨

### I02 — Android capture spike

- Jetpack Ink 1.0.0 기반 pen/highlighter/eraser/pan/zoom
- app-private storage에 atomic local commit
- Galaxy Tab 실기기에서 latency, palm rejection와 pressure/tilt 확인
- 완료 기준: process kill과 offline 이후 동일 document 복원

### I03 — Ink object publish

- existing BlobStore와 object publish 사용
- idempotent upload/finalize와 manifest CAS
- 완료 기준: retry와 backend restart에서 object 중복·부분 노출 없음

### I04 — Deterministic render와 spatial evidence

- backend/native shared fixture의 preview 일치 검증
- bounded region crop과 `ArtifactRegion` retrieval
- 완료 기준: AI 응답 evidence에서 원본 영역으로 정확히 이동

### I05 — Audio alignment

- optional audio capture와 timeline segment 저장
- region에서 관련 audio 후보 재생
- 완료 기준: 실기기 test에서 기록한 uncertainty 범위 안에 seek

### I06 — Local projection

- OCR/shape/connector adapter port와 deterministic fake
- 실제 local engine은 fake end-to-end 통과 후 연결
- 완료 기준: projection 삭제 후 동일 source에서 rebuild

### I07 — Architecture review proposal

- region-scoped question, answer와 evidence 표시
- ADR/task proposal 생성과 accept/reject
- 완료 기준: accepted artifact에서 model과 input evidence 역추적 가능

### I08 — Product gate

- 실제 아키텍처 sketch 세션을 반복 측정
- capture failure, evidence navigation, proposal 채택률과 수정률 기록
- 완료 기준: 단순 필기 대비 검토·정리 시간을 줄였다는 사용 증거 확보

## 장점

- 기존 object storage, security와 retrieval 투자를 그대로 사용한다.
- Samsung hardware 전용 API에 핵심 원본 format이 종속되지 않는다.
- 원본 stroke를 보존해 OCR과 diagram model을 교체할 수 있다.
- AI 답변과 생성물이 정확한 그림 영역과 음성 근거로 역추적된다.
- Android capture와 desktop 관리 역할이 명확하다.

## 단점

- native Android feature와 PWA를 함께 운영해야 한다.
- JSON stroke document는 binary encoding보다 크며 실제 측정이 필요하다.
- 편집된 original revision과 기존 evidence의 stale 처리가 복잡하다.
- 공간·시간 evidence UI는 일반 Markdown 검색보다 구현 비용이 높다.
- Samsung Notes나 Goodnotes와 필기 기능 breadth를 직접 비교하면 초기에는 부족하다.

## 대안

- PWA Canvas/Pointer Events만 사용: 코드 공유는 쉽지만 premium S펜 UX와 background/offline
  안정성 위험이 커 기본안에서 제외한다.
- Samsung 전용 SDK에 결합: Galaxy 최적화에는 유리하지만 Android 공식 지원 범위와
  portability를 축소하므로 제외한다.
- Jetpack serialized stroke를 manifest 없이 그대로 원본으로 사용: capture는 빠르지만
  document/layer/timeline/provenance 계약이 부족해 adapter cache로만 사용한다.
- MyScript iink를 전체 editor로 채택: 필기 인식은 빠르지만 licensing과 vendor format
  종속성이 생긴다. OCR/diagram processor adapter 후보로만 유지한다.
- 필기 엔진 자체 개발: 장기 통제력은 높지만 제품 차별 가설과 무관한 latency/rendering
  연구 비용이 커 제외한다.

## 운영 고려사항

- `OriginalInk`, original audio, manifest와 accepted provenance를 우선 backup한다.
- capture 시작 전 app-private storage 여유와 microphone permission을 확인한다.
- stroke/sample/document size, render pixel과 processing CPU에 hard limit을 둔다.
- crash report와 log에 stroke payload, OCR text와 region image를 넣지 않는다.
- Android dependency version, device model, input tool과 renderer version을 provenance가 아닌
  진단 metadata로 기록하되 민감한 device identifier는 수집하지 않는다.
- rendering/OCR processor fingerprint가 바뀌면 derived cache를 새 namespace에서 재생성한다.
- native capture가 없어도 desktop에서 original download, preview와 accepted Markdown 조회는
  가능해야 한다.

## 중단 조건

- Galaxy Tab 실기기에서 writing latency와 palm rejection이 반복 사용 기준을 충족하지 못함
- native capture와 server publish 사이에서 원본 유실을 재현 가능하게 방지하지 못함
- region evidence가 original revision 이후 잘못된 위치를 조용히 가리킴
- local projection 없이는 사용 가치가 없고 cloud-only 처리 승인이 지나치게 빈번함
- 사용자가 architecture review보다 일반 필기 기능 parity를 핵심 가치로 요구함
- accepted ADR/task가 원본 evidence와 provenance를 안정적으로 역추적하지 못함
