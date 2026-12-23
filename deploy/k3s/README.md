# KnowledgeOS k3s 리허설 배포 가이드 (PinkPG)

이 디렉터리는 PinkPG 단일 노드 k3s(`pinkpg.hs`, `apps` 네임스페이스)에서 **운영 `/data/AppData/obsidian` 원본과 운영 NPM을 건드리지 않고** KnowledgeOS를 격리 리허설하기 위한 Kustomize 매니페스트와 운영 스크립트를 담는다.

## 설계 원칙 (PinkPG k3s 운영 기준 준수)

- **단일 Writer**: `knowledgeos-backend`는 `replicas: 1`, `strategy: Recreate`로 구성해 Vault 파일과 SQLite(`/data/state`) 동시 쓰기를 차단한다.
- **운영 데이터 격리**: `local-path` 기반 전용 PVC(`knowledgeos-rehearsal-vault`, `knowledgeos-rehearsal-state`)를 사용한다. 초기 실행 시 비어 있으면 `seed-rehearsal-vault` initContainer가 합성 Vault(`team/notes/welcome.md`, `team/private/secret-note.md`)를 생성한다.
- **모니터링 제외 라벨**: 리허설 중에는 Pod 템플릿에 `monitoring.pinkpg.hs/exclude: "true"`를 부여한다. 운영 전환 승인 후 제거한다.
- **Secret 미포함**: Git에 자격 증명을 저장하지 않는다. `bootstrap-rehearsal-accounts.sh`는 로컬 `0600` 파일에 리허설 키를 생성하고 검증용 해시를 `apps/knowledgeos-web-accounts` Secret에 적용한다. 호스팅 모드의 DB 접속 정보는 Vaultwarden 및 ExternalSecret으로 공급하며, 사용자 비밀번호 해시는 계정 DB에 저장한다.
- **모니터 타이머 보호**: `deploy-and-verify-rehearsal.sh --execute`는 변경 전 `k3s-observability-monitor.timer`, `k3s-incident-monitor.timer`, `k3s-incident-worker.timer`의 상태를 기록하고 원래 `active`였던 타이머만 일시 중지한 뒤, 종료(`trap EXIT`) 시 원래 상태로 복구 및 `list-timers`를 확인한다.

## 1단계: 로컬 이미지 빌드 및 k3s containerd 적재 (sudo 필요)

```bash
# 저장소 루트에서 이미지 빌드
docker build -f docker/backend.Dockerfile -t localhost/pinkpg/knowledgeos-backend:0.1.0-k3s .
docker build -f docker/frontend.Dockerfile -t localhost/pinkpg/knowledgeos-frontend:0.1.0-k3s .

# 이미지 ID 검증 후 k3s containerd로 적재 (유일한 sudo 단계)
sudo deploy/k3s/import-images-to-k3s.sh
```

## 2단계: Preflight 및 k3s 기동·검증 (비-sudo)

```bash
# 읽기 전용 사전 점검 (모니터 타이머 미중지, server-side dry-run)
deploy/k3s/deploy-and-verify-rehearsal.sh --check

# 모니터 타이머 보호 → Secret 생성 → k3s 적용 → 3회 연속 검증 → 타이머 원복
deploy/k3s/deploy-and-verify-rehearsal.sh --execute
```

## 3단계: NPM HTTPS 연결 및 접속 (`https://kos.laevateinn.duckdns.org`)

2026-12-23 08:21 KST에 합성 Vault HTTPS 경로를 활성화했다. NPM 루프백에서 HTTP 리다이렉트, 웹 화면, 상태 API, 미인증 차단, HTTPS 로그인과 MCP를 3회 연속 검증했다. PinkPG에서 도메인 이름으로 접속해 editor·reader 로그인과 MCP 폴더 권한도 확인했다.

기존 Let's Encrypt 인증서(`npm-17`)가 남아 있는 NPM Proxy Host 6을 `knowledgeos-frontend.apps.svc.cluster.local:8080`으로 연결한다.

```bash
# 읽기 전용 사전 점검 (기존 4개 운영 경로 + Proxy Host 6 상태 확인)
python3 deploy/k3s/manage-npm-route.py --check

# backend Trusted Origin 확인·필요 시 갱신 → NPM 백업·활성화 → 인증 포함 3회 연속 검증
python3 deploy/k3s/manage-npm-route.py --enable

# NPM 경로 비활성화(롤백)
python3 deploy/k3s/manage-npm-route.py --disable
```

- 브라우저·Galaxy·Desktop 접속 주소: `https://kos.laevateinn.duckdns.org`
- 내장 MCP Streamable HTTP 주소: `https://kos.laevateinn.duckdns.org/mcp`
- 계정: `editor` (전체 Vault) 또는 `reader` (`team/notes` 읽기 전용)
- 로그인 키 파일 위치: `~/.local/state/knowledgeos-rehearsal/editor.key`, `reader.key` (권한 `0600`)

`--enable`은 실행 중인 백엔드의 Origin과 로컬 editor 키를 확인한 뒤 모니터 타이머를 일시 중지한다. Origin이 다르면 KnowledgeOS ConfigMap의 Trusted Origin만 갱신하고 백엔드를 재시작한다. 기존 HTTPS 경로, 브라우저 로그인, MCP 인증 검증이 실패하면 Proxy Host 6과 변경한 Trusted Origin을 이전 상태로 복원한다. 검증과 복원이 끝나면 타이머 상태와 일정을 확인한다.

클러스터 내부에서만 임시로 열려면 `kubectl -n apps port-forward svc/knowledgeos-frontend 8080:8080`을 사용한다(단, `KNOWLEDGEOS_TRUSTED_ORIGIN`이 HTTPS일 때는 브라우저 로그인에 HTTPS 도메인을 사용).

## 선택: 운영 Vault 사본 리허설

운영 `/data/AppData/obsidian` 원본은 직접 마운트하지 않는다. 사본 검증이 필요하면 백업·복사본을 리허설 Pod의 `/data/knowledge`로 복사해 테스트한다.

## 롤백 / 정리

```bash
# 워크로드·Service·ConfigMap 제거 (PVC·Secret은 보존)
deploy/k3s/deploy-and-verify-rehearsal.sh --rollback

# 리허설 PVC·Secret까지 완전 삭제가 필요할 때
kubectl -n apps delete pvc knowledgeos-rehearsal-vault knowledgeos-rehearsal-state
kubectl -n apps delete secret knowledgeos-web-accounts
```

## 운영 전환 시 후속 작업 (별도 승인 범위)

1. `/data/k3s/workloads/apps/knowledgeos/` 및 `/data/k3s/cluster/storage/apps/`로 정식 매니페스트 이관
2. DB 접속 정보를 위한 Vaultwarden 항목과 `apps` ESO `ExternalSecret`을 구성하고 호스팅 계정을 준비한다.
3. `KNOWLEDGEOS_TRUSTED_ORIGIN`을 `https://<도메인>`으로 변경하고 `monitoring.pinkpg.hs/exclude` 라벨 제거
4. `edge/nginx-proxy-manager`에서 `http://knowledgeos-frontend.apps.svc.cluster.local:8080` HTTPS Proxy Host 연결 및 3회 연속 검증

## 호스팅 계정 로그인

`deploy/k3s-hosted-accounts`는 기존 k3s 배포에 계정 DB용 Secret 참조를 추가한다. 이 overlay로 합성 Vault에서 계정 로그인을 검증할 수 있다. Vaultwarden의 로그인 항목 `KnowledgeOS-DB-PW`에는 비밀번호 필드에 전체 PostgreSQL 접속 URL을 저장한다. ExternalSecret은 항목 UUID와 `password` 속성을 참조해 `apps/knowledgeos-postgres`의 `accounts-url`로 공급한다. 값은 Vaultwarden에서 관리한다.

1. 계정 DB에 [스키마](../../backend/schemas/web-accounts.sql)를 설치한다. 서비스 역할에 `knowledgeos_auth` 스키마의 `USAGE`와 `knowledgeos_auth.knowledgeos_web_accounts` 테이블의 `SELECT` 권한을 부여한다. 계정 작성은 스키마 `USAGE`와 테이블 쓰기 권한을 가진 별도 관리자 자격 증명으로 실행한다. 이전 스키마 파일로 `public`에 테이블을 만든 경우 같은 SQL이 기존 테이블을 옮긴다. 서비스 역할에 새 스키마의 `USAGE`를 부여한 뒤 새 백엔드를 기동한다.
2. 관리자 DB URL을 `KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL`로 주입한 Bash에서 다음 명령으로 계정을 만든다. 비밀번호는 15자 이상, UTF-8 256바이트 이하다.

   ```bash
   read -rs -p 'KnowledgeOS 비밀번호: ' knowledgeos_password
   printf '\n'
   printf '%s' "$knowledgeos_password" | knowledgeos-backend set-web-account pink editor ''
   unset knowledgeos_password
   ```

3. 백엔드는 PostgreSQL 연결에 TLS를 요구하고 시스템 신뢰 저장소로 서버 이름과 인증서를 검증한다. 사설 CA를 사용하는 경우 CA PEM을 마운트하고 `KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE`에 파일 경로를 지정한다.
4. HTTPS Origin을 설정한 배포에서 overlay를 적용한다. 백엔드는 시작 시 계정을 읽으므로 계정 추가·비밀번호 변경·권한 변경 후 재시작한다. 재시작하면 기존 웹 세션이 만료된다.

사용자 비밀번호는 Argon2id 해시만 계정 DB에 저장한다. DB 모드에서는 기존 계정 파일의 랜덤 키를 MCP 인증에 사용하며 웹 비밀번호로 받아들이지 않는다. PostgreSQL 계정과 파일 계정의 ID는 서로 달라야 한다. 기존 독립 실행 앱과 리허설에서는 설정된 랜덤 키로 기존 로그인 흐름을 사용할 수 있다.
