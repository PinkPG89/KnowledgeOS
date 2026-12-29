#!/usr/bin/env bash
set -Eeuo pipefail

# Isolated Docker end-to-end verification + outage & backup/restore drill
# for KnowledgeOS release candidate images (0.2.0-rc1-k3s).
# Does NOT touch k3s, existing 0.1.0-k3s tags, live PVCs, or real Vault data.

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
backend_image="${KNOWLEDGEOS_RC_BACKEND_IMAGE:-localhost/pinkpg/knowledgeos-backend:0.2.0-rc1-k3s}"
frontend_image="${KNOWLEDGEOS_RC_FRONTEND_IMAGE:-localhost/pinkpg/knowledgeos-frontend:0.2.0-rc1-k3s}"
pg_image="${KNOWLEDGEOS_PG_IMAGE:-postgres:18.7-alpine}"

run_id="kos-rc-drill-$$"
net_name="${run_id}-net"
pg_primary="${run_id}-pg"
pg_restored="${run_id}-pg-restored"
be_primary="${run_id}-backend"
fe_primary="${run_id}-frontend"
be_restored="${run_id}-backend-restored"

work_dir=$(mktemp -d "/tmp/${run_id}.XXXXXX")
chmod 755 "$work_dir"

cleanup() {
  docker rm -f "$fe_primary" "$be_primary" "$be_restored" "$pg_primary" "$pg_restored" >/dev/null 2>&1 || true
  docker network rm "$net_name" >/dev/null 2>&1 || true
  chmod -R u+rwX "$work_dir" >/dev/null 2>&1 || true
  rm -rf "$work_dir"
}
trap cleanup EXIT

mkdir -p "$work_dir/vault/team/notes" "$work_dir/state" "$work_dir/backup" "$work_dir/restored-vault" "$work_dir/restored-state" "$work_dir/tls"
chmod 777 "$work_dir/vault" "$work_dir/vault/team" "$work_dir/vault/team/notes" "$work_dir/state" "$work_dir/restored-vault" "$work_dir/restored-state"

# Generate ephemeral CA + server cert with SAN for both primary and restored PG containers (VerifyFull TLS drill)
openssl req -x509 -newkey rsa:2048 -nodes -days 1 \
  -subj "/CN=knowledgeos-drill-ca" \
  -keyout "$work_dir/tls/ca.key" -out "$work_dir/tls/ca.crt" >/dev/null 2>&1
cat > "$work_dir/tls/pg-san.cnf" <<EOF
[req]
distinguished_name = dn
req_extensions = v3_req
prompt = no
[dn]
CN = ${pg_primary}
[v3_req]
subjectAltName = DNS:${pg_primary},DNS:${pg_restored}
EOF
openssl req -newkey rsa:2048 -nodes \
  -config "$work_dir/tls/pg-san.cnf" \
  -keyout "$work_dir/tls/server.key" -out "$work_dir/tls/server.csr" >/dev/null 2>&1
openssl x509 -req -in "$work_dir/tls/server.csr" \
  -CA "$work_dir/tls/ca.crt" -CAkey "$work_dir/tls/ca.key" -CAcreateserial \
  -out "$work_dir/tls/server.crt" -days 1 \
  -extfile "$work_dir/tls/pg-san.cnf" -extensions v3_req >/dev/null 2>&1
chmod 644 "$work_dir/tls/ca.crt" "$work_dir/tls/server.crt"
chmod 600 "$work_dir/tls/server.key"

cat > "$work_dir/vault/team/notes/welcome.md" <<'MD'
# 복구 검증 기준 노트
KnowledgeOS 0.2.0-rc1-k3s 백업 및 복원 무결성 검증용 합성 문서입니다.
MD
chmod 666 "$work_dir/vault/team/notes/welcome.md"

pg_pass="kos_drill_pg_pass_$(date +%s)"
admin_pass="PinkDrillAdminPass2026!"

echo "[1/7] Starting isolated network and TLS-enabled PostgreSQL 18.7 (${pg_image})..."
docker network create "$net_name" >/dev/null
docker run -d --name "$pg_primary" --network "$net_name" \
  -e POSTGRES_DB=knowledgeos \
  -e POSTGRES_USER=knowledgeos_runtime \
  -e POSTGRES_PASSWORD="$pg_pass" \
  -v "$work_dir/tls/server.crt:/tmp/server.crt:ro" \
  -v "$work_dir/tls/server.key:/tmp/server.key:ro" \
  "$pg_image" \
  sh -c 'cp /tmp/server.crt /tmp/pg.crt && cp /tmp/server.key /tmp/pg.key && chown postgres:postgres /tmp/pg.crt /tmp/pg.key && chmod 600 /tmp/pg.key && exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tmp/pg.crt -c ssl_key_file=/tmp/pg.key' >/dev/null

for _ in $(seq 1 30); do
  if docker exec "$pg_primary" pg_isready -h 127.0.0.1 -U knowledgeos_runtime -d knowledgeos >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
docker exec "$pg_primary" pg_isready -h 127.0.0.1 -U knowledgeos_runtime -d knowledgeos >/dev/null

echo "[2/7] Applying v2 auth schema and bootstrapping isolated drill admin..."
docker exec -i "$pg_primary" psql -v ON_ERROR_STOP=1 -U knowledgeos_runtime -d knowledgeos \
  < "$repo_root/backend/schemas/web-accounts.sql" >/dev/null

pg_url="postgres://knowledgeos_runtime:${pg_pass}@${pg_primary}:5432/knowledgeos?sslmode=require"

docker run --rm --network "$net_name" \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL="$pg_url" \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE=/etc/knowledgeos/postgres-ca/ca.crt \
  -e KNOWLEDGEOS_PASSWORD="$admin_pass" \
  -v "$work_dir/tls/ca.crt:/etc/knowledgeos/postgres-ca/ca.crt:ro" \
  --entrypoint /bin/sh \
  "$backend_image" \
  -c 'printf "%s" "$KNOWLEDGEOS_PASSWORD" | /usr/local/bin/knowledgeos-backend set-web-account --admin drilladmin editor ""' >/dev/null

echo "[3/7] Starting RC backend and frontend containers..."
docker run -d --name "$be_primary" --network "$net_name" --network-alias backend \
  -e KNOWLEDGEOS_BIND_ADDRESS=0.0.0.0:3000 \
  -e KNOWLEDGEOS_KNOWLEDGE_ROOT=/data/knowledge \
  -e KNOWLEDGEOS_STATE_ROOT=/data/state \
  -e KNOWLEDGEOS_TRUSTED_ORIGIN=https://drill.knowledgeos.local \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL="$pg_url" \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE=/etc/knowledgeos/postgres-ca/ca.crt \
  -v "$work_dir/tls/ca.crt:/etc/knowledgeos/postgres-ca/ca.crt:ro" \
  -v "$work_dir/vault:/data/knowledge" \
  -v "$work_dir/state:/data/state" \
  "$backend_image" >/dev/null

docker run -d --name "$fe_primary" --network "$net_name" \
  -p 127.0.0.1::8080 \
  "$frontend_image" >/dev/null

fe_port=$(docker port "$fe_primary" 8080/tcp | head -n1 | awk -F: '{print $NF}')
base_url="http://127.0.0.1:${fe_port}"

for _ in $(seq 1 30); do
  if curl --fail --silent "${base_url}/api/ready" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done

echo "[4/7] Verifying /healthz, /api/health, /api/ready, /api/web/auth-config, /mcp (3 rounds)..."
for round in 1 2 3; do
  [[ "$(curl --fail --silent "${base_url}/healthz")" == "ok" ]]
  health_json=$(curl --fail --silent "${base_url}/api/health")
  ready_json=$(curl --fail --silent "${base_url}/api/ready")
  auth_cfg_json=$(curl --fail --silent "${base_url}/api/web/auth-config")
  mcp_code=$(curl --silent --output /dev/null --write-out '%{http_code}' \
    -X POST "${base_url}/mcp" \
    -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}')
  [[ "$mcp_code" == "401" ]]
  python3 - "$health_json" "$ready_json" "$auth_cfg_json" <<'PY'
import json, sys
h = json.loads(sys.argv[1])
r = json.loads(sys.argv[2])
a = json.loads(sys.argv[3])
assert h["status"] == "ok" and "knowledge_root" not in h, h
assert r["status"] == "ok" and r["checks"]["vault"] == "ok" and r["checks"]["hosted_auth"] == "ok", r
assert a["hosted_accounts"] is True, a
PY
  echo "  Round ${round} PASS: /healthz=200 /api/health=200 /api/ready=200 /api/web/auth-config=200 /mcp=401"
done

echo "[5/7] Creating Korean note via hosted session & testing outage detection..."
login_headers="$work_dir/login_headers.txt"
login_code=$(curl --silent --dump-header "$login_headers" --output /dev/null --write-out '%{http_code}' \
  -X POST "${base_url}/api/web/session" \
  -H 'Content-Type: application/json' \
  -H 'Origin: https://drill.knowledgeos.local' \
  -H 'X-Forwarded-Proto: https' \
  -d "{\"id\":\"drilladmin\",\"password\":\"${admin_pass}\"}")
[[ "$login_code" == "200" ]]
session_cookie=$(awk 'tolower($1)=="set-cookie:"{sub(/;.*/,"",$2); print $2; exit}' "$login_headers" | tr -d '\r')
[[ -n "$session_cookie" ]]

create_code=$(curl --silent --output "$work_dir/created.json" --write-out '%{http_code}' \
  -H "Cookie: ${session_cookie}" \
  -X POST "${base_url}/api/files" \
  -H 'Content-Type: application/json' \
  -H 'Origin: https://drill.knowledgeos.local' \
  -H 'X-Forwarded-Proto: https' \
  -d '{"path":"team/notes/백업검증.md","content":"# 백업 검증\n격리 복원 확인 키워드: 코발트제이드\n"}')
[[ "$create_code" == "201" ]]
orig_sha=$(sha256sum "$work_dir/vault/team/notes/백업검증.md" | awk '{print $1}')

# Failure 1: Vault read-only -> /api/health 200, /api/ready 503
chmod 555 "$work_dir/vault"
ro_health=$(curl --silent --output /dev/null --write-out '%{http_code}' "${base_url}/api/health")
ro_ready=$(curl --silent --output "$work_dir/ro_ready.json" --write-out '%{http_code}' "${base_url}/api/ready")
[[ "$ro_health" == "200" && "$ro_ready" == "503" ]]
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["checks"]["vault"]=="failed", d' "$work_dir/ro_ready.json"
chmod 777 "$work_dir/vault"
[[ "$(curl --silent --output /dev/null --write-out '%{http_code}' "${base_url}/api/ready")" == "200" ]]
echo "  Outage drill 1 PASS: Vault read-only detected (/api/health=200, /api/ready=503) and recovered (200)"

# Failure 2: PostgreSQL stop -> /api/health 200, /api/ready 503
docker stop "$pg_primary" >/dev/null
pg_down_health=$(curl --silent --output /dev/null --write-out '%{http_code}' "${base_url}/api/health")
pg_down_ready=$(curl --silent --output "$work_dir/pg_ready.json" --write-out '%{http_code}' "${base_url}/api/ready")
[[ "$pg_down_health" == "200" && "$pg_down_ready" == "503" ]]
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["checks"]["hosted_auth"]=="failed", d' "$work_dir/pg_ready.json"
docker start "$pg_primary" >/dev/null
for _ in $(seq 1 20); do
  if [[ "$(curl --silent --output /dev/null --write-out '%{http_code}' "${base_url}/api/ready")" == "200" ]]; then
    break
  fi
  sleep 1
done
[[ "$(curl --silent --output /dev/null --write-out '%{http_code}' "${base_url}/api/ready")" == "200" ]]
echo "  Outage drill 2 PASS: PG outage detected (/api/health=200, /api/ready=503) and recovered (200)"

echo "[6/7] Running consistent backup (Vault + PG dump, excluding derived index)..."
docker stop "$be_primary" >/dev/null
tar -C "$work_dir/vault" -cf "$work_dir/backup/vault.tar" .
docker exec "$pg_primary" pg_dump -U knowledgeos_runtime -d knowledgeos > "$work_dir/backup/knowledgeos.sql"

echo "[7/7] Restoring into brand-new clean PG 18.7 + clean Vault/State and verifying..."
tar -C "$work_dir/restored-vault" -xf "$work_dir/backup/vault.tar"
chmod -R a+rwX "$work_dir/restored-vault"
restored_sha=$(sha256sum "$work_dir/restored-vault/team/notes/백업검증.md" | awk '{print $1}')
[[ "$orig_sha" == "$restored_sha" ]]

docker run -d --name "$pg_restored" --network "$net_name" \
  -e POSTGRES_DB=knowledgeos \
  -e POSTGRES_USER=knowledgeos_runtime \
  -e POSTGRES_PASSWORD="$pg_pass" \
  -v "$work_dir/tls/server.crt:/tmp/server.crt:ro" \
  -v "$work_dir/tls/server.key:/tmp/server.key:ro" \
  "$pg_image" \
  sh -c 'cp /tmp/server.crt /tmp/pg.crt && cp /tmp/server.key /tmp/pg.key && chown postgres:postgres /tmp/pg.crt /tmp/pg.key && chmod 600 /tmp/pg.key && exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/tmp/pg.crt -c ssl_key_file=/tmp/pg.key' >/dev/null

for _ in $(seq 1 30); do
  if docker exec "$pg_restored" pg_isready -h 127.0.0.1 -U knowledgeos_runtime -d knowledgeos >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
docker exec "$pg_restored" pg_isready -h 127.0.0.1 -U knowledgeos_runtime -d knowledgeos >/dev/null
docker exec -i "$pg_restored" psql -v ON_ERROR_STOP=1 -U knowledgeos_runtime -d knowledgeos \
  < "$work_dir/backup/knowledgeos.sql" >/dev/null

pg_restored_url="postgres://knowledgeos_runtime:${pg_pass}@${pg_restored}:5432/knowledgeos?sslmode=require"
docker run -d --name "$be_restored" --network "$net_name" \
  -p 127.0.0.1::3000 \
  -e KNOWLEDGEOS_BIND_ADDRESS=0.0.0.0:3000 \
  -e KNOWLEDGEOS_KNOWLEDGE_ROOT=/data/knowledge \
  -e KNOWLEDGEOS_STATE_ROOT=/data/state \
  -e KNOWLEDGEOS_TRUSTED_ORIGIN=https://drill.knowledgeos.local \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL="$pg_restored_url" \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE=/etc/knowledgeos/postgres-ca/ca.crt \
  -v "$work_dir/tls/ca.crt:/etc/knowledgeos/postgres-ca/ca.crt:ro" \
  -v "$work_dir/restored-vault:/data/knowledge" \
  -v "$work_dir/restored-state:/data/state" \
  "$backend_image" >/dev/null

be_restored_port=$(docker port "$be_restored" 3000/tcp | head -n1 | awk -F: '{print $NF}')
restored_url="http://127.0.0.1:${be_restored_port}"

for _ in $(seq 1 30); do
  if curl --fail --silent "${restored_url}/api/ready" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done

restored_headers="$work_dir/restored_headers.txt"
r_login=$(curl --silent --dump-header "$restored_headers" --output /dev/null --write-out '%{http_code}' \
  -X POST "${restored_url}/api/web/session" \
  -H 'Content-Type: application/json' \
  -H 'Origin: https://drill.knowledgeos.local' \
  -H 'X-Forwarded-Proto: https' \
  -d "{\"id\":\"drilladmin\",\"password\":\"${admin_pass}\"}")
[[ "$r_login" == "200" ]]
restored_cookie=$(awk 'tolower($1)=="set-cookie:"{sub(/;.*/,"",$2); print $2; exit}' "$restored_headers" | tr -d '\r')
[[ -n "$restored_cookie" ]]

search_json=$(curl --fail --silent -H "Cookie: ${restored_cookie}" \
  "${restored_url}/api/search?q=%EC%BD%94%EB%B0%9C%ED%8A%B8%EC%A0%9C%EC%9D%B4%EB%93%9C")
python3 - "$search_json" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
paths = [r["path"] for r in d["results"]]
assert "team/notes/백업검증.md" in paths, d
PY

echo "ALL CHECKS PASSED: RC images verified, outage drills passed, backup/restore SHA-256 (${restored_sha}) and search index regeneration verified."
