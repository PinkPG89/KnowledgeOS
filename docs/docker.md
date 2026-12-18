# Docker Runtime

- 상태: repository 개발 Compose + 2026-07-23 운영 절차 이력

## 목적

현재 저장소의 Dockerfile 및 Compose는 Rust backend binary와 Linux filesystem·non-root·Vault bind mount를 구성한다. 제품 웹은 React PWA를 사용한다. [개발 안내](development.md)에는 웹 세션과 계정 파일 설정이 있다. Markdown Vault는 image에 복사하지 않고 host directory를 `/data/knowledge`로 mount하므로 Source of Truth 원칙을 유지합니다.

중앙 서버의 동기화 및 PostgreSQL 구성은 [아키텍처](architecture.md)와 [Object 저장 계약](object-storage-contract.md)을 따른다. 데스크톱 독립형은 설치 패키지에서 로컬 코어를 실행하도록 설계하고 Docker를 설치 조건으로 두지 않는다.

## 과거 개인 서버 운영 절차

아래 주소와 실행 명령은 2026-07-23 운영 문서 기준 기록이다. 실제 현재 서비스 주소·배포·권한은 운영 가이드와 활성 구성을 확인해 재검증해야 한다. 본 문서 정리에서 운영 환경을 조회하거나 변경하지 않았다.

개발용 repository Compose와 개인 서버 운영 Compose를 구분합니다.

- 개발용 backend-only Compose: `/data/Ai-Workspace/KnowledgeOS/compose.yaml`
- 개인 서버 운영 Compose: `/data/docker-stacks/apps/knowledgeos/compose.yaml`
- 개인 서버 shared Vault: `/data/AppData/obsidian`
- 운영 UI: `http://127.0.0.1:3030`
- Nginx Proxy Manager upstream: `knowledgeos:8080`

## 실행

개인 서버에서는 `/data/docker-stacks`의 Compose를 기준으로 frontend와 backend를 함께 실행합니다.

```bash
docker compose -f /data/docker-stacks/apps/knowledgeos/compose.yaml up --build --detach
docker compose -f /data/docker-stacks/apps/knowledgeos/compose.yaml ps
```

다른 localhost UI port가 필요하면 `KNOWLEDGEOS_PORT`를 지정합니다.

```bash
KNOWLEDGEOS_PORT=3035 KNOWLEDGEOS_TRUSTED_ORIGIN=http://127.0.0.1:3035 \
  docker compose -f /data/docker-stacks/apps/knowledgeos/compose.yaml up --build --detach
```

## Smoke Test

container가 healthy 상태가 된 뒤 UI, same-origin API와 Tree API를 확인합니다.

```bash
curl --fail http://127.0.0.1:3030/healthz
curl --fail http://127.0.0.1:3030/api/health
# 인증된 Tree 요청은 현재 웹 세션 계약에 따라 별도 검증
```

기존 `./docker/smoke.sh`는 repository 개발용 backend Compose의 Create, Read, Atomic Update와 bind mount 동작을 검증하기 위한 초기 스크립트다. 인증 도입 후의 실행 절차는 [개발 안내](development.md#로컬-실행)와 [웹 세션 계약](api.md#웹-세션과-markdown-권한)을 따른다.

## 종료

```bash
docker compose -f /data/docker-stacks/apps/knowledgeos/compose.yaml down
```

## 운영 고려사항

- runtime image는 non-root 사용자로 실행하고 Linux capability를 모두 제거합니다.
- container root filesystem은 read-only이며 Vault bind mount와 제한된 `/tmp`만 쓸 수 있습니다.
- Rust backend는 internal network에만 연결하며 host port를 노출하지 않습니다.
- frontend만 external `frontend` network에 연결해 Nginx Proxy Manager가 접근합니다.
- SilverBullet은 2026-08-15 퇴역했으며 공유 Vault `/data/AppData/obsidian`은 보존했습니다. 다른 외부 편집기를 함께 사용할 때는 external watcher와 conflict UX 완성 전까지 동시 편집을 피합니다.
- TLS와 외부 인증은 Nginx Proxy Manager에서 별도로 구성합니다.
- Native session exchange는 browser `Origin`을 exact match하므로 외부 URL과 port를 바꾸면
  `KNOWLEDGEOS_TRUSTED_ORIGIN`도 함께 변경합니다. Network-exposed origin은 HTTPS만 허용하고,
  repository 개발 Compose의 평문 HTTP port는 `127.0.0.1`에만 publish합니다.
