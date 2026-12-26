# KnowledgeOS 재점검 · 2026-12-19

[첫 점검](project-review-2026-12-19.md)과 같은 HEAD `b2959ec`에서 **커밋 전 작업 트리**를 검사했다. macOS 27.2.1 arm64, Node 26.0.0, JDK 21 환경이다. 이전 보고서의 수치는 변경 전 기록이다.

**우선 확인할 사항**은 변경 파일 누락, SQLite 실행 경로, 웹 회귀 테스트다. 검사 시작 시 추적 파일 변경 81개와 미추적 파일 27개가 있었다. 미추적 파일에는 새 Rust 모듈, Android 네트워크 정책, React 테스트가 포함된다. 추적 파일만 커밋하면 새 모듈이 누락되므로 전체 변경 목록을 확인하고 별도 체크아웃에서 빌드해야 한다.

## 보안·품질 재검증

| 항목 | 이전 → 현재 | 판정 |
|---|---|---|
| RustSec 백엔드 / Mac | 취약점 8 / 3 → 0 / 0 | 각 잠금 파일에 유지보수 중단 경고 3건씩 남음 |
| npm 전체 / 운영 | 35 / 2 → 0 / 0 | 전체와 운영을 각각 감사했다. 운영은 전체에 포함된다. |
| 백엔드 | 281 통과·12 실패 → 299 통과·실패 및 무시 0 | 미지원 OS 차단과 테스트 대역을 검증했다. macOS 네이티브 키 저장소는 여전히 미지원이며 관련 경로는 503을 반환한다. [초기화](../backend/src/native_provisioning.rs#L77) |
| Mac | 15 → 15 통과 | 로컬 Axum 3건 포함. arm64 릴리스 .app 생성과 로컬 서명 검증 통과. GUI 수동 회귀는 미실시 |
| 웹 | 옵션 적용 시 117 → 기본 환경 47 통과 | 임시 복사본에서 npm ci 후 validate도 통과. 12개 테스트 파일, 포맷·타입·빌드·PWA 통과. DocumentPane 청크 666.84 kB 경고 |
| Galaxy | 미실행 → Debug·Release 각 8건 통과 | 동일 테스트를 변형별로 재실행했다. Rust Ink fixture 일치, APK 두 종류 생성, Release lint 오류 0·경고 6. Release는 미서명 |
| Rust 품질 | 추가 검사 | 양쪽 fmt 실패. 백엔드 5개, Mac 2개 파일. Clippy 경고를 오류로 처리하면 백엔드 lib 11개, lib test 19개 진단이 중복되며 Mac은 통과 |

RustSec 경고는 [zvariant](https://rustsec.org/advisories/RUSTSEC-2026-0370.html), [zbus_names](https://rustsec.org/advisories/RUSTSEC-2026-0371.html), [zvariant_derive](https://rustsec.org/advisories/RUSTSEC-2026-0372.html)다. 상위 의존성과 대상 OS별 포함 여부를 추적한다. 감사 결과는 공개 권고와 잠금 파일의 일치 여부를 나타낸다.

Galaxy는 [빌드 설정](../apps/galaxy/app/build.gradle.kts)과 실제 APK의 Manifest 및 연결된 XML을 대조했다. Debug 평문 허용, Release 평문 차단을 확인했다. [Android 네트워크 설정](https://developer.android.com/privacy-and-security/security-config) 기준으로 릴리스 정책이 분리됐다. 실기기 HTTPS 로그인·게시는 미검증이다.

## 리팩터링과 다음 작업

1. **SQLite 실행 연결** — [저장소 인터페이스](../backend/src/infrastructure/object_storage.rs)와 SQLite 구현이 추가됐다. [계약 테스트 2건](../backend/tests/object_storage_contract.rs)은 권한·멱등성·원본 보존·부분 실패 복구를 통과했다. [일반 초기화](../backend/src/state.rs#L215)는 PostgreSQL만 선택한다. 독립형 모드로 실행해 원격 DB 없이 게시·재시작·조회·수정을 검증해야 한다.
2. **React 회귀 보강** — Vue 파일과 기존 테스트 13개 파일을 제거하고 React 테스트 3개 파일을 추가했다. 409 충돌과 읽기 전용 UI를 확인했다. 기존 document.spec.ts의 저장 중 추가 편집, 늦게 도착한 응답 무시, 서버 해시 변경 시 복구 초안 격리, 초안 삭제 실패에 대응하는 React 시나리오는 확인하지 못했다. 테스트 수 감소만으로 기능 손실을 단정할 수 없다.
3. **Rust 품질 복구** — fmt 차이는 backend의 key_metadata_store/audit.rs, object_pg.rs, object_storage.rs, native_provisioning.rs, object_storage_contract.rs와 Mac의 session.rs, tests.rs에 있다. Clippy는 불필요한 async, 복잡한 타입, 중첩 조건, 긴 함수 등을 보고했다. 기존 경고와 신규 경고를 구분한 뒤 정리한다.
4. **분리된 모듈 후속** — Mac app.rs는 8개, key_metadata_store.rs는 6개, vault_ops.rs는 3개 파일로 분리됐다. 다음 분리 후보는 Mac app/ui.rs 1,137행이다. 화면별 동작 테스트를 먼저 확보한다.

[기존 TODO](../TODO.md)의 미체크 항목은 19개다. Mac 패키징과 SQLite 어댑터는 부분 진척이 있어 19개를 모두 미구현으로 볼 수 없다. 공통 데스크톱과 독립 실행, 양방향 동기화, Galaxy 다중 노트·웹 오프라인 자료, MCP·보호 자료 복제 및 운영 전환은 여전히 후속 범위다.

## 재현 명령

저장소 루트에서 실행한다. cargo-audit 0.23.0, Android SDK 경로와 Gradle이 필요하다.

```sh
(cd backend && cargo audit && cargo test --locked --no-fail-fast)
(cd apps/macos && cargo audit)
KNOWLEDGEOS_BACKEND_BIN="$PWD/backend/target/debug/knowledgeos-backend" cargo test --locked --manifest-path apps/macos/Cargo.toml -- --include-ignored
scripts/package-macos.sh
for p in backend apps/macos; do
  (cd "$p" && cargo fmt --check)
  (cd "$p" && cargo clippy --locked --all-targets -- -D warnings)
done
(cd frontend && npm audit && npm audit --omit=dev && npm run validate)
export ANDROID_HOME="$HOME/Library/Android/sdk"
gradle -p apps/galaxy/ink-contract verifyInkFixture
gradle -p apps/galaxy :app:testDebugUnitTest --rerun :app:testReleaseUnitTest --rerun
gradle -p apps/galaxy :app:assembleDebug :app:assembleRelease :app:lintRelease
```

Ubuntu·Windows·Galaxy 실기기, PostgreSQL 실연동, Android 종속성 취약점 전용 감사, 운영 Vault 검사는 수행하지 않았다. Android lint는 종속성 취약점 감사와 별도다.
