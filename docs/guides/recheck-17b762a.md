# KnowledgeOS 재점검 및 리팩터링 후보 · 2026-12-20

macOS 27.3 arm64에서 main `17b762a4afbb0ea9d238699c7a87ba2746cc54cf`를 검사했다. [지난 점검](recheck-bd4e5c5.md)에서 실패한 백엔드 stable Clippy는 통과했다. **다음 검증은 Galaxy에서 사용자가 실제 PDF 파일을 저장하고 다시 열 수 있는지 확인하는 일이다.**

## 기능 완료 기준 재검토

- [NoteScreen.kt 291~298행](../../apps/galaxy/app/src/main/kotlin/dev/pinkpg/knowledgeos/galaxy/ui/NoteScreen.kt#L291)의 PDF 내보내기 버튼은 바이트 배열을 만들고 크기와 페이지 수를 표시한다. 버튼 처리에는 저장 위치 선택, 파일 쓰기, 공유 호출이 없다. 생성 테스트가 통과해도 사용자가 결과물을 받을 수 없다. 저장 또는 공유가 끝난 시점에 성공을 알리고 취소·쓰기 실패·다중 페이지 재열람을 검증한다.
- [SamsungNotesImporter](../../apps/galaxy/app/src/main/kotlin/dev/pinkpg/knowledgeos/galaxy/migration/SamsungNotesImporter.kt)와 PDF 원본·주석 저장 구현은 있다. 앱의 main 소스에서 가져오기 객체 생성이나 화면 호출은 확인하지 못했다. 샘플 PDF와 SDOCX를 선택하고 가져온 자료를 재시작 후 열어 원본과 주석을 대조해야 한다.
- [TODO](../../TODO.md)의 미체크 항목은 14개에서 9개로 줄었다. 체크된 ‘일상 필기와 PDF 주석’에서 파일 전달과 주석 재열람을 별도 검증 항목으로 분리할 것을 권한다. 기존 노트 이전과 한국어 OCR, 기기 간 원본 hash 대조도 남아 있다.

## 리팩터링 제안

우선순위는 데이터 보존과 회귀 위험을 기준으로 정했다. 아래 항목은 구조 개선 제안이며 이번 점검에서 소스는 수정하지 않았다.

| 순서 | 대상과 근거 | 분리 방법 및 통과 기준 |
|---|---|---|
| 1 | [Rust 동기화 클라이언트](../../backend/src/infrastructure/sync_store/client.rs) 1,219행. 디스크 스캔, 원격 이벤트, 충돌 해결, SQL이 한 파일에 있다. | 623행부터 변경 작업 생성, 714행부터 원격 이벤트 적용, 840행부터 DB 접근을 나눈다. 트랜잭션은 호출자가 소유하도록 유지한다. 재시작 후 미전송 편집·충돌·커서가 함께 보존되는지 확인한다. |
| 2 | [Galaxy LocalVaultRepository](../../apps/galaxy/app/src/main/kotlin/dev/pinkpg/knowledgeos/galaxy/storage/LocalVaultRepository.kt) 735행. 노트 저장·검색과 수신 변경·전송 대기열·충돌 기록을 함께 관리한다. | 파일과 인덱스 저장, 동기화 상태 저장, 검색을 분리한다. 잠금과 쓰기 순서는 한곳에서 관리한다. 저장 중단 후 재시작과 중복 수신 시 원문 및 대기열 보존을 검증한다. |
| 3 | [웹 syncClient.ts](../../frontend/src/services/syncClient.ts#L335) 605행. HTTP 호출, 오프라인 편집, 동기화 순서, 스냅샷·증분 적용이 섞여 있다. | HTTP 전송과 동기화 진행을 분리한다. 스냅샷과 증분의 문서 갱신·충돌 판정은 공통 규칙과 각 경로의 차이를 테스트로 고정한 뒤 정리한다. 로그아웃 격리·용량 부족·재스냅샷 회귀를 유지한다. |
| 4 | [데스크톱 ui.rs](../../apps/desktop/src/app/ui.rs) 1,385행. 로그인, 동기화, 탐색, 편집이 한 파일에 있다. | sync_panel 332행, list 505행, document_pane 884행을 화면별로 옮긴다. 작업 요청과 상태 전이 규칙은 공유한다. 좁은 창·한글 입력·미저장 초안·충돌 선택을 회귀 검증한다. |
| 5 | [서버 동기화](../../backend/src/infrastructure/sync_store/server.rs) 1,041행. 작업 적용은 이미 server_apply.rs로 분리됐다. | 기기 등록·폐기, Vault와 Object 변경 수집, 변경 로그·멱등 처리 기록을 분리한다. 동일 작업 재전송, 기기 폐기, 링크 묶음 원자성 테스트를 유지한다. |

## 실행 결과

| 검사 | 결과 |
|---|---|
| RustSec 및 npm 감사 | 백엔드·데스크톱·웹 전체·웹 운영 의존성에서 알려진 취약점 일치 0건. Rust 양쪽에 zbus_names, zvariant, zvariant_derive 유지보수 중단 경고 각 3건 |
| Rust 품질 | 두 크레이트 모두 stable fmt와 Clippy 0.1.97 및 0.1.100의 `--locked --all-targets -- -D warnings` 통과 |
| 백엔드 | 313건 통과, 무시 0건. [동기화 계약 8건](../../backend/tests/sync_contract.rs)에 첨부 원본 보존, 링크 묶음 이동, Ink 양방향 변경, 로컬 충돌 해결 포함 |
| 데스크톱 | 로컬 서버 양방향 동기화와 충돌 해결 포함 22건 통과. 백엔드 포함 arm64 앱 생성 및 로컬 서명 검증 통과 |
| 웹 | npm run validate 통과. 55건 중 오프라인 관련 4건 추가. DocumentPane JS 666.84 kB로 번들 크기 경고가 남았다. |
| Galaxy | Debug·Release 각 16건 통과. Ink fixture 일치. Release 빌드 통과, lint 오류 0건·경고 6건 |

이번에 실행하지 않은 범위는 Windows·Ubuntu, 실제 Galaxy 및 GUI 수동 회귀, 실기기 간 동기화, PostgreSQL 실연동, Android 의존성 전용 감사와 운영 환경이다. 잠금 파일 감사 결과는 서비스 전체의 보안 보증으로 해석할 수 없다.
