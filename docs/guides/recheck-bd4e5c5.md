# KnowledgeOS 재점검 · 2026-12-20

macOS 27.3 arm64, main `bd4e5c534c52c896376a4f7c46563aa3fe6e51a5` 기준이다. [이전 점검](recheck-29921c2.md) 이후 SQLite 독립 실행, React 초안 회귀, 동기화 계약 검증이 추가됐다.

## 첫 후속 작업

백엔드 Clippy는 저장소 루트에서 아래 첫 명령은 통과했고 두 번째는 실패했다. 각각 Clippy 0.1.97과 0.1.100이다. backend 디렉터리 안에서도 stable 실패가 재현됐다. [CI](../../.github/workflows/desktop-ci.yml)는 stable을 지정한다. 원격 CI 실행 결과는 확인하지 않았다.

```sh
cargo clippy --locked --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo +stable clippy --locked --manifest-path backend/Cargo.toml --all-targets -- -D warnings
```

라이브러리 진단은 [native_session.rs](../../backend/src/api/native_session.rs#L34)와 [web_session.rs](../../backend/src/api/web_session.rs#L26)의 불필요한 async, [path.rs](../../backend/src/domain/path.rs#L63)의 중복 must_use다. 테스트 빌드는 빈 값 단언 8건을 포함해 총 11건이다. 수정 후 두 명령과 백엔드 전체 테스트를 다시 확인한다.

## 확인 결과

| 검사 | 결과 |
|---|---|
| RustSec·npm 감사 | 백엔드·데스크톱·웹 전체·웹 운영 잠금 파일에서 알려진 취약점 0건. Rust 양쪽에 zbus_names, zvariant, zvariant_derive 유지보수 중단 경고 각 3건 |
| 백엔드 | 309건 통과, 무시 0건. SQLite 생성·재시작·조회·수정 통과 |
| 데스크톱 | 21건 통과. 로컬 Axum과 독립 실행, 초안 복구, 단일 쓰기 검증 포함. 양쪽 Rust fmt와 데스크톱 Clippy 통과. 백엔드 포함 arm64 앱 패키징 및 로컬 서명 검증 통과 |
| 웹 | npm run validate 통과. 51건 중 저장 중 편집, 지연 응답, 복구 초안 격리, 삭제 실패 검증 4건 추가 |
| Galaxy | Debug·Release 각 8건 통과. Ink fixture 일치. Release 빌드 통과, lint 오류 0건·경고 6건 |

[동기화 계약 4건](../../backend/tests/sync_contract.rs)은 기기 범위·철회, 멱등 처리와 경로 충돌, 이동·삭제·복원과 재스냅샷, 두 로컬 Vault의 오프라인 충돌·재시작 복구를 검증했다. 실제 두 기기에서 GUI를 통한 동기화는 미검증이다.

[TODO](../../TODO.md) 미체크 항목은 19개에서 14개로 줄었다. 데스크톱 동기화 UI, 다중 파일 링크 변경 묶음, 첨부 업로드, Object 양방향 변경, PostgreSQL 중앙 동기화 어댑터가 남았다. 리팩터링 후보는 sync_store/server.rs의 작업 적용과 변경 로그 처리, client.rs의 전송 대기열과 충돌 복구다. 분리 시 기존 계약과 재시작 후 원본 보존을 회귀 기준으로 삼는다.

Ubuntu·Windows·Galaxy 실기기, 수동 GUI, PostgreSQL 실연동, Android 의존성 전용 감사와 운영 환경은 검사하지 않았다.
