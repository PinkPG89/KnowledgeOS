# KnowledgeOS 재점검 · 29921c2

2026-12-19 macOS arm64에서 main의 커밋된 소스를 검증했다. 이전 보고서의 apps/macos 경로는 apps/desktop으로 바뀌었다. 이전 미추적 소스 누락 우려와 Rust 포맷 오류는 이번 검사에서 해소됐다.

| 검사 | 결과 |
|---|---|
| cargo audit 및 npm audit | 백엔드·데스크톱·웹 전체·웹 운영 의존성 모두 알려진 취약점 0건. Rust 양쪽에 zbus_names, zvariant, zvariant_derive 유지보수 중단 경고 각 3건 |
| 백엔드 | 299건 통과. fmt 통과. Clippy 경고를 오류로 취급하면 lib 11개, lib test 19개 진단으로 실패한다. 두 집계는 중복된다. |
| 데스크톱 | 로컬 Axum 연동 포함 18건 통과. fmt·Clippy·arm64 릴리스 패키징·로컬 서명 검증 통과 |
| 웹 | npm run validate 통과. 47건 통과 |
| Galaxy | Debug와 Release 단위 테스트 각 8건 통과. Ink fixture 일치. Release 빌드 통과. lint 오류 0건, 경고 6건 |

## 남은 작업

1. backend에서 `cargo clippy --locked --all-targets -- -D warnings`로 재현한다. 불필요한 async, 중첩 조건, 타입 복잡도 및 테스트 단언을 확인한다. [현재 CI](../../.github/workflows/desktop-ci.yml)는 데스크톱 Clippy만 실행한다.
2. [일반 초기화](../../backend/src/state.rs#L215)는 여전히 PostgreSQL을 선택한다. SQLite 계약 테스트와 독립 실행을 구분하고 원격 DB 없이 생성·재시작·조회·수정을 확인한다.
3. React 저장 중 추가 편집과 복구 초안 격리 시나리오, Windows·Linux 실행, macOS GUI, Galaxy 실기기 검증을 [TODO](../../TODO.md)와 대조한다. 미체크 19개에는 부분 구현이 포함된다.

Windows·Linux 실행, PostgreSQL 실연동, GUI 수동 회귀, Galaxy 실기기 및 Android 의존성 전용 보안 감사는 수행하지 않았다. 잠금 파일 감사 결과만으로 서비스 전체의 안전성을 판정할 수 없다.
