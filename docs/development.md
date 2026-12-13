# KnowledgeOS 개발 안내

작업 순서는 [TODO](../TODO.md), 제품 범위와 작업 식별자는 [로드맵](roadmap.md)과 [구현 계획](incremental-implementation-plan.md)을 기준으로 확인한다. 변경한 계약과 실행 결과는 해당 설계 문서에 남긴다. 호스팅 후보 검증은 [미확인 항목](unknown.md)에 기록한다.

## 로컬 실행

Rust stable과 `frontend/package.json`의 `engines` 조건을 충족하는 Node.js를 사용한다. 저장소 루트에서 아래 명령으로 합성 Vault와 읽기·편집 계정을 만든다. 실제 계정 파일을 설정할 때도 로그인 키는 무작위 32바이트를 소문자 16진수 64자리로 인코딩해 사용한다. Axum은 계정 파일의 SHA-256 digest로 키를 검증한다.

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

다른 터미널에서 React 개발 서버를 시작하고 `http://127.0.0.1:5173`을 연다. Backend 기본 주소는 `127.0.0.1:3000`이다. 변경한 경우 Vite의 `VITE_BACKEND_ORIGIN`을 맞춘다.

```bash
npm --prefix frontend ci
npm --prefix frontend run dev -- --host 127.0.0.1 --port 5173 --strictPort
```

계정 이름 `reader` 또는 `editor`와 해당 `.key` 파일의 값으로 로그인한다. `reader`는 `team/notes`의 문서를 조회·검색할 수 있다. `editor`는 같은 폴더의 문서를 생성·수정할 수 있다. 충돌을 재현하려면 편집기에서 초안을 작성한 뒤 같은 파일을 디스크에서 먼저 수정하고 브라우저에서 저장한다. `409` 후 디스크 내용과 새로고침 또는 동일 계정 재로그인 뒤의 브라우저 초안을 확인한다.

계정 파일은 Vault 밖에 둔다. `root`를 빈 문자열로 지정하면 계정 역할을 Vault 전체에 적용한다. 계정이 없으면 보호된 Markdown API는 접근을 거절한다. 계정 파일 변경은 Axum 재시작 시 적용되며 기존 웹 세션은 만료된다. 운영 구성에서 `KNOWLEDGEOS_TRUSTED_ORIGIN`에는 브라우저가 접근하는 HTTPS origin을 지정한다. [웹 API 계약](api.md#웹-세션과-markdown-권한)

React 초안은 브라우저 origin과 계정 ID별 IndexedDB에 저장된다. 같은 계정으로 다시 로그인하면 초안을 복구할 수 있다. 로그인 도입 전에 생성된 초안은 기존 `knowledgeos` IndexedDB에 보존된다. 기존 초안에는 소유자 정보가 없어 복구가 필요하면 브라우저의 Application 탭에서 내용을 확인해 해당 계정의 문서로 옮긴다. 동일 origin에서 계정 ID는 동일 사용자에게 유지한다.

컨테이너로 검증할 때는 [Docker 실행 안내](docker.md)를 확인한다. 저장소 루트 Compose는 backend 개발용이며 웹 로그인에 필요한 계정 파일의 읽기 전용 마운트와 환경 변수는 별도로 지정한다.

## 개발 항목과 검증

| 영역 | 파일 또는 경로 | 검증 |
| --- | --- | --- |
| Markdown HTTP | [`backend/src/api/`](../backend/src/api/) | 파일 읽기·생성·수정, Tree, Search 계약 테스트 |
| 웹 세션 | [`backend/tests/web_access_contract.rs`](../backend/tests/web_access_contract.rs) | 미인증 요청, 폴더 경계, 역할, origin, 충돌 및 로그아웃 검증 |
| 저장소와 인덱스 | [`backend/src/infrastructure/`](../backend/src/infrastructure/) | 경로 격리, atomic update, startup·incremental index 테스트 |
| Ink 계약 | [`backend/tests/ink_document_contract.rs`](../backend/tests/ink_document_contract.rs) | 정상·오류 fixture와 후속 Android encoder 호환성 |
| React PWA | [`frontend/src/react/`](../frontend/src/react/) | 파일 탐색·검색·딥링크 테스트, Chromium 저장 충돌·초안 복구·오프라인 App Shell 확인 |

```bash
cargo fmt --manifest-path backend/Cargo.toml --all -- --check
cargo clippy --locked --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path backend/Cargo.toml
npm --prefix frontend run validate
```

후보 서버 검증에는 대상 태그와 이미지 digest 또는 commit, fixture, 실행 명령, 데이터 차이, 결과를 기록한다. 소스 확인, 격리 실행, 모바일 실기기, 운영 통합은 각각 검증한 범위까지 기록한다.
