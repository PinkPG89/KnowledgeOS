# KnowledgeOS k3s 신규 배포 후보 (`0.2.0-rc4-k3s`) 및 복구 절차

> **승인 게이트**: 이 디렉터리는 기존 `0.1.0-k3s`·`0.2.0-rc1..rc3-k3s` 태그와 `knowledgeos-rehearsal-{vault,state}` PVC를 보존한 상태에서 신규 배포 후보(`0.2.0-rc4-k3s`)와 복구 절차를 준비하기 위한 매니페스트·검증 스크립트다. 실제 k3s 적재(`sudo`), `kubectl apply`, 인증 전환, PVC 전환, 삭제, `git push`는 **핑크님 별도 승인 후에만** 실행한다.

## 1. 현재 운영 리허설 상태 대비 해소 사항

- 기존 `0.1.0-k3s` 배포에서는 `/api/health`만 200을 반환하고 `/api/ready` 및 `/api/web/auth-config`가 404였다.
- 신규 후보 `0.2.0-rc4-k3s`는 다음을 포함한다:
  - `/api/health` (내부 경로 미노출 liveness) 및 `/api/ready` (Vault 쓰기 가능·호스팅 DB·선택 의존성 readiness 분리)
  - `/api/web/auth-config` 및 호스팅 계정 v2 스키마·초대/관리자 API
  - 기존 hosted `sslmode=require` + `native-tls` (`verify-full` 동등 CA·SAN 검증) 정책 유지 및 연결 오류 원인 로깅
  - 서드파티 `keyring` 제거(Linux `0700`/`0600`·AEAD 키스토어, Windows Credential Manager 직접 호출) 및 보안 의존성 패치(`parse5 8.1.1`, `glob 15.0.21`, `minimatch 11.0.33`)
  - P0 동기화 원본 보존(원격 삭제 실패 처리·이동 후 구 파일 삭제 실패 롤백·다중 페이지/청크 스냅샷·MCP 민감정보 마스킹 보호)
  - 프론트엔드 PWA 오프라인 원자 저장·동기화·Vault 정리·보안 헤더(`CSP`, `X-Frame-Options`, `nosniff`, `Referrer-Policy`) 및 편집기 청크 분리(Vite 기본 임계값 경고 0건)

## 2. 사전 격리 검증 (운영 무영향 · 비-sudo)

```bash
# 1) 기존 0.1.0-k3s 및 0.2.0-rc1..rc3 태그를 건드리지 않고 신규 후보 태그 빌드
docker build -f docker/backend.Dockerfile -t localhost/pinkpg/knowledgeos-backend:0.2.0-rc4-k3s .
docker build -f docker/frontend.Dockerfile -t localhost/pinkpg/knowledgeos-frontend:0.2.0-rc4-k3s .

# 2) 격리 Docker + PostgreSQL 18.7에서 TLS CA/SAN 거부 구분·최소권한 역할 분리·API·장애감지·백업·클린복원 일괄 검증
bash deploy/k3s-release-candidate/verify-rc-and-backup-drill.sh
```

## 3. 승인 후 k3s 리허설 배포 절차 (기존 `0.1.0-k3s` 및 rehearsal PVC 보존)

1. **사전 백업 (PVC 스냅샷 확보)**:
   ```bash
   # 단일 writer 유지: 백업 전 일관된 복구 지점 확인
   kubectl -n apps get deployment knowledgeos-backend knowledgeos-frontend -o wide
   kubectl -n apps get pvc knowledgeos-rehearsal-vault knowledgeos-rehearsal-state
   ```
2. **모니터 타이머 상태 기록 및 보호** (`deploy/k3s/deploy-and-verify-rehearsal.sh`와 동일 원칙):
   - 변경 전 `k3s-observability-monitor.timer`, `k3s-incident-monitor.timer`, `k3s-incident-worker.timer`의 `enabled`/`active` 상태 기록
   - 원래 `active`인 타이머만 중지하고, 모든 변경·검증 종료 시 원래 상태 복구 및 `systemctl --user list-timers --all` 확인
3. **신규 후보 이미지 k3s containerd 적재 (유일한 sudo 단계, 기존 태그 보존)**:
   ```bash
   BACKEND_ID=$(docker image inspect localhost/pinkpg/knowledgeos-backend:0.2.0-rc4-k3s --format '{{.Id}}')
   FRONTEND_ID=$(docker image inspect localhost/pinkpg/knowledgeos-frontend:0.2.0-rc4-k3s --format '{{.Id}}')
   sudo KNOWLEDGEOS_RC_BACKEND_ID="$BACKEND_ID" KNOWLEDGEOS_RC_FRONTEND_ID="$FRONTEND_ID" \
     bash deploy/k3s-release-candidate/import-rc-images-to-k3s.sh
   ```
4. **Kustomize 적용 및 3회 연속 검증**:
   ```bash
   kubectl apply -k deploy/k3s-release-candidate --dry-run=server
   kubectl apply -k deploy/k3s-release-candidate
   kubectl -n apps rollout status deployment/knowledgeos-backend --timeout=120s
   kubectl -n apps rollout status deployment/knowledgeos-frontend --timeout=120s
   # 3회 연속 /healthz, /api/health, /api/ready, /api/web/auth-config(200), /mcp(401) 검증
   ```

## 4. 즉시 롤백 절차 (`0.1.0-k3s` 복귀)

기존 `0.1.0-k3s` 이미지 태그와 이전 ReplicaSet 스펙(`/api/health` 프로브 포함) 및 rehearsal PVC가 보존되어 있으므로 장애 시 `rollout undo`로 즉시 복귀한다.

> **주의**: 현재 저장소의 `deploy/k3s/backend.yaml`은 이미 `/api/ready` 프로브를 사용하므로 `0.1.0-k3s` 롤백 시 `kubectl apply -k deploy/k3s`를 실행하면 `startupProbe`가 404로 실패한다. 반드시 `rollout undo`를 사용한다.

```bash
kubectl -n apps rollout undo deployment/knowledgeos-backend deployment/knowledgeos-frontend
kubectl -n apps rollout status deployment/knowledgeos-backend --timeout=120s
kubectl -n apps rollout status deployment/knowledgeos-frontend --timeout=120s
```

호스팅 PostgreSQL 계정(`deploy/k3s-hosted-accounts`)으로의 정식 인증 전환 및 `knowledgeos-vault`/`knowledgeos-state` 운영 PVC 전환은 위 리허설 검증과 별도 승인 이후 진행한다.

> **Secret 공급 확인**: `apps/knowledgeos-postgres` `ExternalSecret`이 `Ready=True (SecretSynced)` 상태로 확인되었으므로, 호스팅 인증 전환 시에도 DB 비밀번호는 기존 ESO/Secret 경로(`apps/knowledgeos-postgres` `accounts-url`)만 사용하며 사용자에게 별도 입력을 요청하지 않는다.
