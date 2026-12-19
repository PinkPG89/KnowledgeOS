# KnowledgeOS 로드맵

- 갱신: 2026-12-19
- 현재 작업 및 체크 상태: [TODO](../../TODO.md)
- 제품 기준: [제품 설계](vision.md), [아키텍처](../architecture/overview.md), [데이터 모델과 동기화 계약](../architecture/data-and-sync.md)

기존 Markdown·Object·AI·Galaxy 기능을 기반으로 로컬 독립 실행과 Windows 지원을 검증한 뒤 기기 간 동기화를 완성한다. 이미 구현된 기능과 실행·검증 절차는 [개발 가이드](../guides/development.md)에 보존한다. 아래 단계는 구현 목표와 완료 기준을 정의한다.

## 1. 기존 기능 기준선 확정

- Mac mini에서 링크·첨부·폴더 생성·이동·휴지통 복원과 `.app` 패키징을 재현한다.
- Galaxy Tab에서 S펜·팜 리젝션·오프라인 저장·강제 종료 후 복원과 현재 Ink 게시를 확인한다.
- 기존 Markdown API, React 딥링크·편집·충돌·초안, Object API(`SqliteObjectStorage`/`PgObjectStorage`)와 AI 근거 초안의 회귀 테스트를 유지한다.

완료 조건은 [Obsidian 대체 기준](../guides/obsidian-migration.md#obsidian-대체-완료-기준)과 [삼성 노트 대체 기준](vision.md#삼성-노트-대체-완료-기준) 중 이미 구현된 기능에 해당하는 테스트의 결과를 남기는 것이다. 실기기 검증은 다음 단계 로컬 개발과 병렬로 진행할 수 있다.

## 2. 공통 데스크톱과 독립형 Vault

- 현 Rust·egui 데스크톱을 공통 구조로 정리한다. 기존 `apps/macos`에 있는 UI와 API, draft, attachment 로직을 재사용한다.
- macOS·Windows·Linux의 데이터 경로, viewer, 사용자 범위 IPC, 자격증명과 파일 접근을 검증한다. 로컬 Axum 프로세스 시작·종료·복구와 single writer를 앱에 연결한다.
- 사용자가 로컬 Vault를 선택하고 중앙 서버 계정 없이 초기화·로그인·Markdown 생성/편집/검색/링크/첨부/이동/삭제/복원을 수행한다. 독립형 상태와 동기화 등록 상태를 구분한다.
- Windows x86_64와 Linux x86_64 패키징, macOS arm64 회귀, 한글 IME·한글/공백 경로·단축키·화면 배율을 실기기에서 확인한다.
- Object 저장 계층(`KnowledgeObjectStorage` + `SqliteObjectStorage`)을 기반으로 PostgreSQL 없이 기기에 보관한 Object를 열고 수정하는 수직 기능을 검증한다.

완료 조건은 인터넷·중앙 서버·원격 DB를 끈 상태에서 앱을 처음 설정하고 노트 작성·검색·저장·앱 재시작·첨부 및 Object 재열람까지 수행하는 것이다. 로컬 코어 비정상 종료, 디스크 쓰기 실패 및 기존 문서의 충돌도 검증한다. Windows 경로·권한 안전성이 확보된 후 Windows 지원을 선언한다.

## 3. Portable Vault 양방향 동기화

1. **영속 계약.** 논리 Vault와 기기·entity ID, 로컬 base/hash, outbox, journal, 중앙 revision·receipt·변경 로그와 tombstone을 도입한다. 현재 Markdown/첨부 파일을 원문 변경 없이 등록한다.
2. **서버 동기화.** 기기 등록·폐기, 권한 범위 snapshot과 cursor, 조건부 operation, 원본 전송 및 멱등 재시도 구현을 검증한다. 기존 REST·AI 저장과 외부 파일 변경도 같은 변경 로그를 통과하도록 연결한다.
3. **두 데스크톱 실증.** 독립형 Vault를 빈 서버에 최초 등록하고 다른 기기로 내려받는다. 연결을 끊고 양쪽에서 문서를 작성·수정한 뒤 다시 연결해 수렴과 충돌 복구를 검증한다.
4. **정리와 복구.** 첨부, 폴더 이동·링크 갱신, 삭제·휴지통 복원, 오래된 기기의 재등록, 서버 복원 이후 stale cursor, 권한 철회 및 전송 실패를 검증한다.
5. **Object 동기화.** Ink/Voice의 기존 immutable blob과 manifest 계약을 사용해 최초 게시, 갱신, 다운로드 및 revision 충돌을 검증한다.

[데이터 모델과 동기화 계약](../architecture/data-and-sync.md)을 따른다. 이 단계의 승인 기준은 아래 교차 검증 표 전체다.

## 4. Galaxy 및 웹 오프라인 확장

- Galaxy의 단일 페이지 로컬 저장과 현재 멱등 게시 구현을 다중 노트 작업공간, 저장된 Markdown·Ink 목록/검색/열람, 영속 변경 작업 및 양방향 sync에 연결한다. 연결 복구와 앱 재시작 후 pending 작업이 유지되어야 한다.
- React PWA는 기존 IndexedDB 초안과 service worker를 유지하고 승인된 오프라인 보관 자료의 원본/첨부, 검색, outbox와 cursor를 도입한다. storage eviction, 계정 격리, 서비스 데이터 마이그레이션과 앱 업데이트를 검증한다.
- Galaxy·Mac·Windows·웹에서 동일한 ID와 중앙 확정 revision을 확인한다. 모바일과 웹의 오프라인 범위는 내려받은 자료로 명시한다. 카메라·S펜·PDF 등 기기별 사용성 및 다중 페이지 필기, PDF 주석·검색·이전은 [제품 품질 기준](vision.md#삼성-노트-대체-완료-기준)에 따라 진행한다.

## 5. 운영 전환 및 AI 확장

- 승인된 Obsidian Vault 사본으로 OS 간 파일명 호환성, 원본/첨부/링크, 동기화 및 백업 복원을 리허설한다. 운영 전환은 [Obsidian 전환 가이드](../guides/obsidian-migration.md)의 승인 조건을 적용한다.
- 중앙 PostgreSQL과 파일 원본, 로컬 미동기화 작업을 일관된 지점에서 백업·복원한다.
- 내장 MCP 읽기 어댑터([API 명세](../specs/api.md#내장-mcp-계획)), Voice Object 및 근거 검색 확장은 기존 계약과 실제 클라이언트 요구에 따라 진행할 수 있다. 원격 AI와 Secure Vault 복제는 권한·key lifecycle·회수·복원이 검증된 범위에서 확장한다.

## 교차 검증 표

Local-first 및 Windows 확장의 미확인 항목과 통과 조건을 통합 관리한다. 검증 시 대상 커밋/태그, fixture, 실행 명령과 결과를 [개발 가이드](../guides/development.md) 또는 [TODO](../../TODO.md)에 연결한다.

| 시나리오 | 통과 조건 |
| --- | --- |
| 오프라인 첫 실행 · 로컬 프로세스 | 중앙 서버·WAN·원격 DB 없이 macOS/Windows/Linux 설치 패키지에서 실제 로컬 Vault를 열고 문서 생성·검색·저장·재시작이 성공한다. 다른 OS 사용자와 임의 로컬 HTTP 호출자가 인증을 우회할 수 없다. |
| 장애 중 로컬 commit | 디스크 부족, 파일 교체 및 SQLite/PG commit 전후 강제 종료를 주입한다. 성공으로 표시한 원본, pending operation, 확정 receipt, scope와 blob/manifest가 재기동 후 모두 보존된다. |
| 최초 동기화 | 두 기기에서 한글·공백 경로, Markdown·첨부·Object 원본의 ID/path/revision/SHA-256을 비교한다. snapshot 중 추가 변경을 만들어 증분 로그 누락이 없는지 확인한다. |
| 재시도와 중복 | 응답을 유실시키고 같은 operation을 재전송한다. 한 번만 확정되고 이전과 같은 receipt를 얻는다. 같은 ID에 payload를 바꾸면 거부된다. |
| 동시 수정 | 두 기기를 단절해 같은 문서 또는 Object를 수정한다. 한 revision이 확정되고 나머지 편집과 기준 원본이 보존돼 사용자 해결 후 동기화된다. |
| 이동·삭제 | 폴더 이동·링크 갱신 도중 장애, 삭제와 stale update, 휴지통 복원을 실증한다. 오래된 기기가 삭제 내용을 자동 재생성하지 않는다. |
| 파일명 이식성 · 권한 | 키보드 입력, Unicode normalization, Windows 예약명·경로 길이·대소문자 충돌, symlink·reparse point, macOS/Windows ACL 및 안전한 쓰기/교체를 포함한다. 문제 파일의 원문이 보존되고 다른 파일의 덮어쓰기를 방지한다. |
| 계정·기기 권한 | 서로 다른 계정·기기의 snapshot/changes/blob/operation을 검증한다. 타 계정 정보가 새로 내려받아지지 않고 재연결·계정 변경 시 scope 정책과 자격증명 격리가 적용된다. |
| 기존 Object 확장 | 최초 게시 외에 기존 Object 수정·다운로드 동기화 및 로컬 SQLite Object 상태의 공통 revision/CAS·복구 경계를 검증한다. |
| 복원 | 중앙 DB·원본과 로컬 outbox를 서로 다른 임시 경로로 복원한다. 재스냅샷 후 기존 미전송 편집, tombstone, ID와 hash가 보존된다. |
| 실제 기기 · 브라우저 보관 | Mac mini arm64, Windows x86_64, Linux x86_64, Galaxy Tab(강제 종료·재연결) 및 Chromium PWA(계정 분리·eviction)에서 각 지원 범위의 정상 경로와 장애 복구를 확인한다. |
