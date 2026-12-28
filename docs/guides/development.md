# KnowledgeOS 개발 및 운영 가이드

- 갱신: 2026-12-19
- 작업 우선순위와 체크 상태: [TODO](../../TODO.md) · [로드맵](../product/roadmap.md)
- 설계 기준: [아키텍처](../architecture/overview.md) · [데이터 모델과 동기화 계약](../architecture/data-and-sync.md) · [API 명세](../specs/api.md)

새 작업을 시작할 때 `git status --short --branch`와 `git log -1 --oneline`으로 현재 상태를 확인한다. 개발과 리허설에는 합성 Vault 또는 승인된 사본을 사용한다.

## 로컬 실행

Rust 1.89+ (`backend/Cargo.toml` MSRV, macOS 앱은 1.97+ 권장)와 `frontend/package.json`의 `engines` 조건을 충족하는 Node.js를 사용한다. 저장소 루트에서 아래 명령으로 합성 Vault와 읽기·편집 계정을 만든다. 독립 실행 및 리허설 계정의 무작위 32바이트 로그인 키는 Axum에서 SHA-256 digest로 검증한다. 호스팅 웹·앱 계정은 [PostgreSQL 계정 설정](../../deploy/k3s/README.md#호스팅-계정-로그인)에서 Argon2id 방식으로 추가한다.

```bash
export KNOWLEDGEOS_WEB_TEST_DIR="$(mktemp -d)"
umask 077
python3 - <<'PY'
from hashlib import sha256
import json
import os
from pathlib import Path
import secrets

test_dir = Path(os.environ["KNOWLEDGEOS_WEB_TEST_DIR"])
vault = test_dir / "vault"
for directory, title in (("team/notes", "공유 문서"), ("team/private", "비공개 문서")):
    folder = vault / directory
    folder.mkdir(parents=True)
    (folder / "sample.md").write_text(f"# {title}\n합성검색\n", encoding="utf-8")

accounts = []
for role in ("reader", "editor"):
    key = secrets.token_hex(32)
    (test_dir / f"{role}.key").write_text(key, encoding="ascii")
    accounts.append({
        "id": role,
        "role": role,
        "root": "team/notes",
        "login_token_sha256": sha256(key.encode("ascii")).hexdigest(),
    })
(test_dir / "accounts.json").write_text(json.dumps(accounts), encoding="utf-8")
PY

export KNOWLEDGEOS_KNOWLEDGE_ROOT="$KNOWLEDGEOS_WEB_TEST_DIR/vault"
export KNOWLEDGEOS_STATE_ROOT="$KNOWLEDGEOS_WEB_TEST_DIR/state"
export KNOWLEDGEOS_WEB_ACCOUNTS_FILE="$KNOWLEDGEOS_WEB_TEST_DIR/accounts.json"
export KNOWLEDGEOS_TRUSTED_ORIGIN=http://127.0.0.1:5173
cargo run --locked --manifest-path backend/Cargo.toml
```

다른 터미널에서 React 개발 서버를 시작하고 `http://127.0.0.1:5173`을 연다. Backend 기본 주소는 `127.0.0.1:3000`이며 변경 시 Vite의 `VITE_BACKEND_ORIGIN`을 맞춘다.

```bash
npm --prefix frontend ci
npm --prefix frontend run dev -- --host 127.0.0.1 --port 5173 --strictPort
```

- 계정 이름 `reader` 또는 `editor`와 해당 `.key` 파일 값으로 로그인한다.
- 계정 파일은 Vault 밖에 두며 `root`를 빈 문자열로 지정하면 Vault 전체 권한을 부여한다. 계정 파일 변경은 Axum 재시작 시 적용되고 기존 웹 세션은 만료된다.
- 운영 구성에서 `KNOWLEDGEOS_TRUSTED_ORIGIN`에는 브라우저가 접근하는 HTTPS origin을 지정한다. [웹 세션 계약](../specs/api.md#웹-세션과-markdown-권한)
- React 초안은 origin과 계정 ID별 IndexedDB에 저장된다.

## 데스크톱 앱 (macOS · Windows · Linux)

저장소 루트에서 독립형 로컬 Vault(내장 `knowledgeos-backend` 자동 기동) 또는 예제 모드로 실행할 수 있다.

```sh
cargo build --locked --manifest-path backend/Cargo.toml
# 독립형 로컬 Vault 선택 화면(또는 --vault <경로>로 바로 열기)
cargo run --locked --manifest-path apps/desktop/Cargo.toml
cargo run --locked --manifest-path apps/desktop/Cargo.toml -- --vault ~/Documents/KnowledgeOS
# 서버 없이 메모리 예제 모드
cargo run --locked --manifest-path apps/desktop/Cargo.toml -- --demo
```

독립형 모드에서는 앱이 같은 폴더(번들) 또는 개발 빌드 경로의 `knowledgeos-backend`를 임시 루프백 포트(`127.0.0.1:0`)와 매 실행마다 새로 생성하는 임시 CSPRNG 인증 키로 기동하고, 종료 시 stdin EOF로 안전하게 정리한다. 별도 실행한 로컬 Axum에 접속하려면 시작 화면에서 `서버 연결` 탭을 선택한다.

- **초안 저장 경로** (`KNOWLEDGEOS_DESKTOP_DRAFT_DIR` 또는 `KNOWLEDGEOS_MACOS_DRAFT_DIR`로 재지정 가능):
  - macOS: `~/Library/Application Support/KnowledgeOS/drafts`
  - Windows: `%LOCALAPPDATA%\KnowledgeOS\drafts`
  - Linux: `$XDG_DATA_HOME/knowledgeos/drafts` (기본 `~/.local/share/knowledgeos/drafts`)
- **첨부 뷰어 캐시** (`KNOWLEDGEOS_DESKTOP_ATTACHMENT_DIR` 또는 `KNOWLEDGEOS_MACOS_ATTACHMENT_DIR`로 재지정 가능): 위 각 데이터 경로 아래 `attachments`
- **단축키**: macOS는 `⌘N`/`⌘S`/`⌘F`, Windows·Linux는 `Ctrl+N`/`Ctrl+S`/`Ctrl+F`.

```sh
cargo fmt --manifest-path apps/desktop/Cargo.toml -- --check
cargo clippy --locked --manifest-path apps/desktop/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path apps/desktop/Cargo.toml
cargo build --locked --manifest-path backend/Cargo.toml
cargo test --locked --manifest-path apps/desktop/Cargo.toml -- --include-ignored
```

### macOS 패키징

```sh
scripts/package-macos.sh
```

`scripts/package-macos.sh`는 `aarch64-apple-darwin` 릴리스 빌드(`knowledgeos-desktop` + 내장 `knowledgeos-backend`)와 로컬 서명을 검증한 뒤 `.app` 경로를 출력한다. [데스크톱 UI 디자인 기준](../../apps/desktop/DESIGN.md)

### Windows 패키징 및 테스트

Windows x86_64(PowerShell, Rust 1.97+ · MSVC build tools):

```powershell
cargo run --locked --manifest-path apps/desktop/Cargo.toml -- --demo
./scripts/package-windows.ps1
```

`scripts/package-windows.ps1`은 `apps/desktop/target/windows/KnowledgeOS-<version>-windows-x86_64.zip`을 생성한다. 전체 압축을 풀고 `KnowledgeOS.exe`를 실행한다. 로컬 Vault를 열면 앱이 같은 폴더의 `knowledgeos-backend.exe`를 자동으로 시작한다. `Start-KnowledgeOS-Demo.cmd`는 데모 화면을 열고, `Start-Local-Backend.ps1`은 별도 테스트용 합성 Vault와 `reader`/`editor` 계정을 생성해 `127.0.0.1:3000`으로 백엔드를 시작한다.

창이 열리지 않으면 압축을 푼 폴더에서 `Diagnose-KnowledgeOS.cmd`를 실행한다. 콘솔에 표시되는 `KnowledgeOS-launcher.log`에는 백엔드 파일 유무와 실행 종료 코드가 기록된다. 앱이 시작되면 아래 경로의 `desktop.log`에 Unix 시간, PID, 그래픽 초기화, 첫 UI 프레임과 로컬 백엔드 상태가 기록된다. 시작 시 1 MiB 이상이면 이전 로그를 `desktop.previous.log`로 보관한다.

- Windows `%LOCALAPPDATA%\KnowledgeOS\logs\desktop.log`
- macOS `~/Library/Application Support/KnowledgeOS/logs/desktop.log`
- Linux `$XDG_DATA_HOME/knowledgeos/logs/desktop.log` (기본 `~/.local/share/knowledgeos/logs/desktop.log`)
- 기본 위치에 파일을 열 수 없으면 OS 임시 디렉터리의 `KnowledgeOS/logs/desktop.log`를 사용한다.

로컬 코어 자동 내장 기동과 Windows named pipe IPC는 [로드맵](../product/roadmap.md#2-공통-데스크톱과-독립형-vault)의 후속 범위다.

## Galaxy Android 앱 (로컬 · Docker 빌드)

`apps/galaxy/`는 `debug` 빌드에서만 로컬 개발용 HTTP(`ALLOW_CLEARTEXT_HTTP=true`, 기본 `http://10.0.2.2:3000`)를 허용하고, `release` 빌드에서는 cleartext HTTP를 전면 차단(`usesCleartextTraffic="false"`, 기본 `https://`)한다.

로컬 JDK 17+ / Gradle / Android SDK 35 환경:

```bash
ANDROID_HOME="$HOME/Library/Android/sdk" gradle --no-daemon -p apps/galaxy/ink-contract verifyInkFixture
ANDROID_HOME="$HOME/Library/Android/sdk" gradle --no-daemon -p apps/galaxy :app:testDebugUnitTest :app:testReleaseUnitTest :app:assembleDebug
```

Linux 서버 등 Android Studio 없는 환경에서는 [`docker/android-builder.Dockerfile`](../../docker/android-builder.Dockerfile)로 빌드한다.

```bash
docker build -t knowledgeos-android-builder:local -f docker/android-builder.Dockerfile .
docker run --rm \
  -v "$(pwd):/workspace" \
  -v knowledgeos-gradle-cache:/root/.gradle \
  -e GRADLE_USER_HOME=/root/.gradle \
  knowledgeos-android-builder:local \
  bash -lc "set -euo pipefail
    gradle --no-daemon -p /workspace/apps/galaxy/ink-contract verifyInkFixture
    gradle --no-daemon -p /workspace/apps/galaxy :app:testDebugUnitTest :app:testReleaseUnitTest :app:assembleDebug
    chown -R $(id -u):$(id -g) /workspace/apps/galaxy"
```

생성된 Debug APK(`apps/galaxy/app/build/outputs/apk/debug/app-debug.apk`)는 `adb install -r`로 Galaxy Tab에 설치해 실기기 검증을 수행한다.

## 내장 MCP 실행 및 연결

KnowledgeOS 백엔드는 추가 외부 프로세스 없이 **Streamable HTTP(`POST /mcp`)**와 **로컬 `stdio`(`mcp-stdio`)** 두 가지 MCP 전송을 모두 내장한다. 상세 계약은 [API 명세 · 내장 MCP](../specs/api.md#내장-mcp)를 따른다.

### 1. 로컬 `stdio` 모드 (로그인 없이 로컬 Vault 직접 연결)

```bash
KNOWLEDGEOS_KNOWLEDGE_ROOT="/path/to/vault" \
KNOWLEDGEOS_STATE_ROOT="/path/to/state" \
  knowledgeos-backend mcp-stdio --role editor --root ""
```

- `--role reader`로 읽기 전용, `--root "team/notes"`로 특정 하위 폴더만 제한할 수 있다(환경 변수 `KNOWLEDGEOS_MCP_STDIO_ROLE`, `KNOWLEDGEOS_MCP_STDIO_ROOT`도 지원).
- `stdout`은 순수 JSON-RPC 2.0(NDJSON)만 출력하며 모든 로그는 `stderr`로 출력된다.

### 2. Streamable HTTP 모드 (`POST /mcp`, 원격·다중 계정 권한 적용)

기존 Axum 서버가 떠 있는 주소의 `/mcp` 엔드포인트에 `Authorization: Bearer <account_id>:<login_token>` 헤더로 연결한다(`web_accounts`의 `role`·`root` 경계가 그대로 적용됨).

```bash
curl -sS -X POST http://127.0.0.1:3000/mcp \
  -H "Authorization: Bearer editor:$(cat "$KNOWLEDGEOS_WEB_TEST_DIR/editor.key")" \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
```

### Codex와 Antigravity의 프로젝트 인계

KnowledgeOS를 프로젝트 결정, 검증 결과, 다음 작업의 공용 기록으로 사용한다. 양쪽 클라이언트가 동일한 `/mcp` 엔드포인트와 Vault의 같은 프로젝트 인계 폴더를 바라본다. 예를 들어 Vault에 `agent-handoffs/knowledgeos/`를 만들고 두 클라이언트의 별도 계정에 그 경로를 `root`로 지정한다. 조회만 하는 클라이언트는 `reader`, 노트를 갱신하는 클라이언트는 `editor`를 사용한다. 아래 URL과 계정 이름은 예시다.

**Codex**에서 프로젝트용 `.codex/config.toml`의 MCP 설정을 추가한다. `KNOWLEDGEOS_CODEX_MCP_TOKEN`은 Codex 실행 환경에 주입하며 값의 형식은 `codex-handoff:<login_token>`이다.

```toml
[mcp_servers.knowledgeos]
url = "https://knowledgeos.example/mcp"
bearer_token_env_var = "KNOWLEDGEOS_CODEX_MCP_TOKEN"
```

**Antigravity**에서 프로젝트용 `.agents/mcp_config.json`의 MCP 설정을 추가한다. 예시는 두 번째 계정의 헤더 형식을 보여준다. 실제 토큰을 설정한 파일은 로컬에 두고 커밋 대상에서 제외한다.

```json
{
  "mcpServers": {
    "knowledgeos": {
      "serverUrl": "https://knowledgeos.example/mcp",
      "headers": {
        "Authorization": "Bearer antigravity-handoff:<login_token>"
      }
    }
  }
}
```

두 클라이언트에서 저장소의 [knowledgeos-handoff 스킬](../../.agents/skills/knowledgeos-handoff/SKILL.md)을 사용한다. Codex에서 `$knowledgeos-handoff`, Antigravity에서 `/knowledgeos-handoff`로 요청하고 작업 식별자를 함께 준다. Codex에서 저장한 노트를 Antigravity가 검색·조회·갱신한 뒤 Codex에서 최신 내용을 읽으면 연결을 확인할 수 있다. 합성 Vault 검증은 [MCP 계약 테스트](../../backend/tests/mcp_contract.rs)에 포함한다.

Context Mode 로컬 플러그인은 큰 명령 출력과 로그를 색인해 필요한 부분만 컨텍스트로 돌려주는 용도다. 공유 인계에는 KnowledgeOS와 위 스킬을 사용한다. Context Mode Gateway의 공유 메모리까지 함께 운영하면 프로젝트 결정과 상태가 두 곳에 저장되므로, 공유 인계의 원본은 KnowledgeOS에 둔다.

## Docker 실행 및 운영 고려사항

저장소 루트의 `compose.yaml`은 Rust backend 개발용이며, Markdown Vault는 이미지에 복사하지 않고 호스트 디렉터리를 `/data/knowledge`로 bind mount해 Source of Truth 원칙을 유지한다. 데스크톱 독립형은 Docker를 설치 조건으로 두지 않는다.

- **보안 경계**: runtime image는 non-root 사용자로 실행하고 Linux capability를 모두 제거한다. root filesystem은 read-only이며 Vault bind mount와 제한된 `/tmp`만 쓰기를 허용한다.
- **네트워크**: Rust backend는 internal network에만 두고 host port를 노출하지 않는다. 외부 노출 origin은 HTTPS(`KNOWLEDGEOS_TRUSTED_ORIGIN`)만 허용하며 개발용 평문 HTTP는 `127.0.0.1`에만 publish한다.
- **개인 서버 운영 참고** (2026-07-23 운영 기준): 운영 Compose(`/data/docker-stacks/apps/knowledgeos/compose.yaml`)는 frontend와 backend를 분리 실행하고 TLS·외부 인증은 Nginx Proxy Manager에서 구성한다.
  ```bash
  docker compose -f /data/docker-stacks/apps/knowledgeos/compose.yaml up --build --detach
  curl --fail http://127.0.0.1:3030/healthz
  curl --fail http://127.0.0.1:3030/api/health
  docker compose -f /data/docker-stacks/apps/knowledgeos/compose.yaml down
  ```

## 코드 진입점과 검증 명령

| 영역 | 주요 파일 / 경로 | 검증 내용 |
| --- | --- | --- |
| 백엔드 진입·상태 | [`backend/src/main.rs`](../../backend/src/main.rs), [`config.rs`](../../backend/src/config.rs), [`state.rs`](../../backend/src/state.rs), [`api/mod.rs`](../../backend/src/api/mod.rs) | Axum 라우터, 웹·Native 세션, `Arc<dyn KnowledgeObjectStorage>` 조립 |
| Markdown · Vault | [`backend/src/infrastructure/vault.rs`](../../backend/src/infrastructure/vault.rs), [`markdown_writer.rs`](../../backend/src/infrastructure/markdown_writer.rs), [`vault_ops/`](../../backend/src/infrastructure/vault_ops/) | 경로 격리, atomic write, `links_and_attachments_contract`, `vault_ops_contract` |
| 웹 세션 · AI | [`backend/tests/web_access_contract.rs`](../../backend/tests/web_access_contract.rs), [`ai_drafts_contract.rs`](../../backend/tests/ai_drafts_contract.rs) | 폴더 경계, 역할, origin, `409` 충돌, AI 근거 초안·채택 |
| 내장 MCP | [`backend/src/mcp/`](../../backend/src/mcp/), [`backend/tests/mcp_contract.rs`](../../backend/tests/mcp_contract.rs) | Streamable HTTP(`POST /mcp`) Bearer/Origin·`reader`/`editor` 권한, `base_hash` OCC 쓰기·이동·휴지통, `mcp-stdio` 바이너리 E2E |
| Object 저장 | [`backend/src/infrastructure/object_storage.rs`](../../backend/src/infrastructure/object_storage.rs), [`object_sqlite.rs`](../../backend/src/infrastructure/object_sqlite.rs), [`object_pg.rs`](../../backend/src/infrastructure/object_pg.rs), [`object_storage_contract.rs`](../../backend/tests/object_storage_contract.rs) | `SqliteObjectStorage`·`PgObjectStorage` 공통 계약, Ink 게시·멱등성·reconcile |
| Key 수명주기 | [`backend/src/infrastructure/key_metadata_store/`](../../backend/src/infrastructure/key_metadata_store/), [`guarded_os_keyring_store.rs`](../../backend/src/infrastructure/guarded_os_keyring_store.rs) | SQLite v5 journal/audit, `CredentialBackend` 주입, macOS fail-closed, Native IPC |
| Ink 계약 | [`backend/tests/ink_document_contract.rs`](../../backend/tests/ink_document_contract.rs), [`apps/galaxy/ink-contract/`](../../apps/galaxy/ink-contract/) | Kotlin/Rust cross-runtime Ink v1 fixture |
| 데스크톱 앱 | [`apps/desktop/src/main.rs`](../../apps/desktop/src/main.rs), [`apps/desktop/src/app/`](../../apps/desktop/src/app/), [`platform.rs`](../../apps/desktop/src/platform.rs), [`api.rs`](../../apps/desktop/src/api.rs), [`drafts.rs`](../../apps/desktop/src/drafts.rs), [`attachments.rs`](../../apps/desktop/src/attachments.rs) | 공통 egui UI(macOS/Windows/Linux), OS별 경로·뷰어·파일명 안전화, 라이브 Axum 통합 테스트 |
| Galaxy 앱 | [`apps/galaxy/app/`](../../apps/galaxy/app/) | Jetpack Ink 1.0.0 캡처, 원자 저장, 멱등 게시, debug/release cleartext 정책 |
| React PWA | [`frontend/src/react/`](../../frontend/src/react/), [`frontend/src/services/`](../../frontend/src/services/) | 순수 React/TS 작업공간, IndexedDB 초안, Ink/AI 패널, PWA 빌드 |

### 전체 검증 명령

```bash
# Backend
cargo fmt --manifest-path backend/Cargo.toml --all -- --check
cargo clippy --locked --manifest-path backend/Cargo.toml --lib --bins -- -D warnings
cargo test --locked --manifest-path backend/Cargo.toml
cargo audit --file backend/Cargo.lock

# Desktop (macOS · Windows · Linux)
cargo fmt --manifest-path apps/desktop/Cargo.toml -- --check
cargo clippy --locked --manifest-path apps/desktop/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path apps/desktop/Cargo.toml
cargo audit --file apps/desktop/Cargo.lock

# Frontend (React PWA)
npm --prefix frontend run validate
npm --prefix frontend audit
```

## 작업 인계 기록 규칙

작업을 마칠 때는 완료 범위, 기준 커밋, 변경 파일, 합성 fixture 또는 실기기 환경, 실행 명령과 결과, 남은 확인 사항을 기록한다. [TODO](../../TODO.md)의 항목은 해당 완료 기준을 실제로 검증한 뒤 체크한다. 내장 MCP 계약은 [API 명세](../specs/api.md#내장-mcp)를 따른다.
