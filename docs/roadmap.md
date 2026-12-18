# KnowledgeOS 로드맵

- 갱신: 2026-12-18
- 현재 작업 및 체크 상태: [TODO](../TODO.md)
- 제품 기준: [제품 설계](product-redesign.md), [Local-first 아키텍처](architecture.md), [데이터 모델과 동기화 계약](data-model.md)

기존 Markdown·Object·AI·Galaxy 기능을 기반으로 로컬 독립 실행과 Windows 지원을 검증한 뒤 기기 간 동기화를 완성한다. 이미 구현된 기능과 합성·실기기 검증 기록은 [개발 인수인계](development-handoff.md)와 [개발 안내](development.md)에 보존한다. 아래 단계는 구현 목표와 완료 기준을 정의한다.

## 1. 기존 기능 기준선 확정

- Mac mini에서 링크·첨부·폴더 생성·이동·휴지통 복원과 `.app` 패키징을 재현한다.
- Galaxy Tab에서 S펜·팜 리젝션·오프라인 저장·강제 종료 후 복원과 현재 Ink 게시를 확인한다.
- 기존 Markdown API, React 딥링크·편집·충돌·초안, Object API와 AI 근거 초안의 회귀 테스트를 유지한다.

완료 조건은 [Obsidian 대체 기준](obsidian-vault-migration-plan.md#obsidian-대체-완료-기준)과 [삼성 노트 대체 기준](product-redesign.md#삼성-노트-대체-완료-기준) 중 이미 구현된 기능에 해당하는 테스트의 결과를 남기는 것이다. 실기기 검증은 다음 단계 로컬 개발과 병렬로 진행할 수 있다.

## 2. 공통 데스크톱과 독립형 Vault

- 현 Rust·egui 데스크톱을 공통 구조로 정리한다. 기존 `apps/macos`에 있는 UI와 API, draft, attachment 로직을 재사용한다.
- macOS·Windows·Linux의 데이터 경로, viewer, 사용자 범위 IPC, 자격증명과 파일 접근을 검증한다. 로컬 Axum 프로세스 시작·종료·복구와 single writer를 앱에 연결한다.
- 사용자가 로컬 Vault를 선택하고 중앙 서버 계정 없이 초기화·로그인·Markdown 생성/편집/검색/링크/첨부/이동/삭제/복원을 수행한다. 독립형 상태와 동기화 등록 상태를 구분한다.
- Windows x86_64와 Linux x86_64 패키징, macOS arm64 회귀, 한글 IME·한글/공백 경로·단축키·화면 배율을 실기기에서 확인한다.
- Object 저장 계층은 공통 파일 manifest/blob와 로컬 SQLite 영속 상태 경계를 조립한다. PostgreSQL을 사용하지 않고 기기에 보관한 Object를 열고 수정하는 수직 기능을 검증한다.

완료 조건은 인터넷·중앙 서버·원격 DB를 끈 상태에서 앱을 처음 설정하고 노트 작성·검색·저장·앱 재시작·첨부 및 Object 재열람까지 수행하는 것이다. 로컬 코어 비정상 종료, 디스크 쓰기 실패 및 기존 문서의 충돌도 검증한다. Windows 경로·권한 안전성이 확보된 후 Windows 지원을 선언한다.

## 3. Portable Vault 양방향 동기화

1. **영속 계약.** 논리 Vault와 기기·entity ID, 로컬 base/hash, outbox, journal, 중앙 revision·receipt·변경 로그와 tombstone을 도입한다. 현재 Markdown/첨부 파일을 원문 변경 없이 등록한다.
2. **서버 동기화.** 기기 등록·폐기, 권한 범위 snapshot과 cursor, 조건부 operation, 원본 전송 및 멱등 재시도 구현을 검증한다. 기존 REST·AI 저장과 외부 파일 변경도 같은 변경 로그를 통과하도록 연결한다.
3. **두 데스크톱 실증.** 독립형 Vault를 빈 서버에 최초 등록하고 다른 기기로 내려받는다. 연결을 끊고 양쪽에서 문서를 작성·수정한 뒤 다시 연결해 수렴과 충돌 복구를 검증한다.
4. **정리와 복구.** 첨부, 폴더 이동·링크 갱신, 삭제·휴지통 복원, 오래된 기기의 재등록, 서버 복원 이후 stale cursor, 권한 철회 및 전송 실패를 검증한다.
5. **Object 동기화.** Ink/Voice의 기존 immutable blob과 manifest 계약을 사용해 최초 게시, 갱신, 다운로드 및 revision 충돌을 검증한다.

[데이터 모델의 구체 계약](data-model.md)을 따른다. 이 단계의 승인 기준은 아래 교차 검증 표 전체다.

## 4. Galaxy 및 웹 오프라인 확장

- Galaxy의 단일 페이지 로컬 저장과 현재 멱등 게시 구현을 다중 노트 작업공간, 저장된 Markdown·Ink 목록/검색/열람, 영속 변경 작업 및 양방향 sync에 연결한다. 연결 복구와 앱 재시작 후 pending 작업이 유지되어야 한다.
- React PWA는 기존 IndexedDB 초안과 service worker를 유지하고 승인된 오프라인 보관 자료의 원본/첨부, 검색, outbox와 cursor를 도입한다. storage eviction, 계정 격리, 서비스 데이터 마이그레이션과 앱 업데이트를 검증한다.
- Galaxy·Mac·Windows·웹에서 동일한 ID와 중앙 확정 revision을 확인한다. 모바일과 웹의 오프라인 범위는 내려받은 자료로 명시한다. 카메라·S펜·PDF 등 기기별 사용성 및 다중 페이지 필기, PDF 주석·검색·이전은 [제품 품질 기준](product-redesign.md#삼성-노트-대체-완료-기준)에 따라 진행한다.

## 5. 운영 전환 및 AI 확장

- 승인된 Obsidian Vault 사본으로 OS 간 파일명 호환성, 원본/첨부/링크, 동기화 및 백업 복원을 리허설한다. 운영 전환은 [전환 계획](obsidian-vault-migration-plan.md)의 승인 조건을 적용한다.
- 중앙 PostgreSQL과 파일 원본, 로컬 미동기화 작업을 일관된 지점에서 백업·복원한다.
- 내장 MCP 읽기 어댑터, Voice Object 및 근거 검색 확장은 기존 계약과 실제 클라이언트 요구에 따라 진행할 수 있다. 원격 AI와 Secure Vault 복제는 권한·key lifecycle·회수·복원이 검증된 범위에서 확장한다.

## 교차 검증 표

| 시나리오 | 통과 조건 |
| --- | --- |
| 오프라인 첫 실행 | 중앙 서버가 없을 때 독립형 데스크톱의 설정, 문서 생성·검색·저장·재시작이 성공한다. 등록된 기기는 내려받은 자료를 계속 쓸 수 있다. |
| 장애 중 로컬 commit | 디스크 부족, 파일 교체 및 DB commit 전후 강제 종료를 주입한다. 성공으로 표시한 원본과 pending 작업이 재기동 후 모두 존재한다. |
| 최초 동기화 | 두 기기에서 한글·공백 경로, Markdown·첨부·Object 원본의 ID/path/revision/SHA-256을 비교한다. snapshot 중 추가 변경을 만들어 증분 로그 누락이 없는지 확인한다. |
| 재시도와 중복 | 응답을 유실시키고 같은 operation을 재전송한다. 한 번만 확정되고 이전과 같은 receipt를 얻는다. 같은 ID에 payload를 바꾸면 거부된다. |
| 동시 수정 | 두 기기를 단절해 같은 문서 또는 Object를 수정한다. 한 revision이 확정되고 나머지 편집과 기준 원본이 보존돼 사용자 해결 후 동기화된다. |
| 이동·삭제 | 폴더 이동·링크 갱신 도중 장애, 삭제와 stale update, 휴지통 복원을 실증한다. 오래된 기기가 삭제 내용을 자동 재생성하지 않는다. |
| 파일명 이식성 | 키보드 입력, Unicode normalization, Windows 예약명·경로 길이·대소문자 충돌, symlink·reparse point를 포함한다. 문제 파일의 원문이 보존되고 다른 파일의 덮어쓰기를 방지한다. |
| 권한 | 서로 다른 계정·기기의 snapshot/changes/blob/operation을 검증한다. 타 계정 정보가 새로 내려받아지지 않고 재연결·계정 변경 시 scope 정책이 적용된다. |
| 복원 | 중앙 DB·원본과 로컬 outbox를 서로 다른 임시 경로로 복원한다. 재스냅샷 후 기존 미전송 편집, tombstone, ID와 hash가 보존된다. |
| 실제 기기 | Mac mini arm64, Windows x86_64, Linux x86_64, Galaxy Tab 및 Chromium PWA에서 각 지원 범위의 정상 경로와 장애 복구를 확인한다. |

## 이전 설계와 작업 상세

기존 작업 ID, 테스트 내역과 상세 계약은 [점진 구현 계획](incremental-implementation-plan.md), [Knowledge Object 전환 계획](knowledge-object-migration-plan.md), [Ink 계획](ink-knowledge-object-prototype-plan.md), [Voice 계획](voice-knowledge-object-prototype-plan.md)에 있다. 기존 [Draw.io 로드맵](knowledgeos-roadmap.drawio)은 초기 Markdown/PWA 단계의 설계 기록이다. 이전 로드맵의 전체 체크 상태는 기준 커밋 `6f2fe7a:docs/roadmap.md`에서도 확인할 수 있다. 신규 작업 순서는 이 문서와 TODO를 사용한다.
