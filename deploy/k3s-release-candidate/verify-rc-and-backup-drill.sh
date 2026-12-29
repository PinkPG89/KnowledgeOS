#!/usr/bin/env bash
set -Eeuo pipefail
umask 077

# Isolated Docker end-to-end verification + hosted TLS (verify-full equivalent) negative tests
# + least-privilege DB role separation + outage & backup/restore drill
# for KnowledgeOS release candidate images (0.2.0-rc3-k3s).
# Does NOT touch k3s, existing 0.1.0-k3s / 0.2.0-rc1-k3s / 0.2.0-rc2-k3s tags, live PVCs, or real Vault data.

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
backend_image="${KNOWLEDGEOS_RC_BACKEND_IMAGE:-localhost/pinkpg/knowledgeos-backend:0.2.0-rc3-k3s}"
frontend_image="${KNOWLEDGEOS_RC_FRONTEND_IMAGE:-localhost/pinkpg/knowledgeos-frontend:0.2.0-rc3-k3s}"
pg_image="${KNOWLEDGEOS_PG_IMAGE:-postgres:18.7-alpine}"

host_uid=$(id -u)
host_gid=$(id -g)

run_id="kos-rc-drill-$$"
net_name="${run_id}-net"
pg_primary="${run_id}-pg"
pg_restored="${run_id}-pg-restored"
pg_wrong_san="pg-wrong-san"
be_primary="${run_id}-backend"
fe_primary="${run_id}-frontend"
be_restored="${run_id}-backend-restored"

work_dir=$(mktemp -d "/tmp/${run_id}.XXXXXX")
chmod 0700 "$work_dir"

cleanup() {
  docker rm -f "$fe_primary" "$be_primary" "$be_restored" "$pg_primary" "$pg_restored" >/dev/null 2>&1 || true
  docker network rm "$net_name" >/dev/null 2>&1 || true
  chmod -R u+rwX "$work_dir" >/dev/null 2>&1 || true
  rm -rf "$work_dir"
}
trap cleanup EXIT

mkdir -p \
  "$work_dir/secrets" \
  "$work_dir/tls" \
  "$work_dir/vault/team/notes" \
  "$work_dir/state" \
  "$work_dir/backup" \
  "$work_dir/restored-vault" \
  "$work_dir/restored-state"

# Generate per-run CSPRNG secrets stored only in 0600 files (never passed as CLI arguments).
openssl rand -hex 24 > "$work_dir/secrets/pg_admin_pass"
openssl rand -hex 24 > "$work_dir/secrets/pg_runtime_pass"
openssl rand -hex 24 > "$work_dir/secrets/app_admin_pass"
chmod 0600 \
  "$work_dir/secrets/pg_admin_pass" \
  "$work_dir/secrets/pg_runtime_pass" \
  "$work_dir/secrets/app_admin_pass"

# Generate ephemeral trusted CA + server cert with SAN for primary and restored PG containers,
# plus an independent untrusted CA to verify TLS rejection.
openssl req -x509 -newkey rsa:2048 -nodes -days 1 \
  -subj "/CN=knowledgeos-drill-ca" \
  -keyout "$work_dir/tls/ca.key" -out "$work_dir/tls/ca.crt" >/dev/null 2>&1

openssl req -x509 -newkey rsa:2048 -nodes -days 1 \
  -subj "/CN=knowledgeos-drill-wrong-ca" \
  -keyout "$work_dir/tls/wrong-ca.key" -out "$work_dir/tls/wrong-ca.crt" >/dev/null 2>&1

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
chmod 0600 \
  "$work_dir/tls/ca.key" "$work_dir/tls/ca.crt" \
  "$work_dir/tls/wrong-ca.key" "$work_dir/tls/wrong-ca.crt" \
  "$work_dir/tls/server.key" "$work_dir/tls/server.crt"

# Generate 0600 env-files, pgpass files, SQL role scripts, and login JSON without placing secrets on argv.
python3 - "$work_dir/secrets" "$pg_primary" "$pg_restored" "$pg_wrong_san" <<'PY'
import json
import os
import pathlib
import sys

secrets_dir = pathlib.Path(sys.argv[1])
pg_primary, pg_restored, pg_wrong_san = sys.argv[2], sys.argv[3], sys.argv[4]

pg_admin_pass = (secrets_dir / "pg_admin_pass").read_text().strip()
pg_runtime_pass = (secrets_dir / "pg_runtime_pass").read_text().strip()
app_admin_pass = (secrets_dir / "app_admin_pass").read_text().strip()

def write_secret(name: str, content: str) -> None:
    path = secrets_dir / name
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        fh.write(content)

write_secret("pg-admin.pgpass", f"*:5432:knowledgeos:postgres:{pg_admin_pass}\n")
write_secret("pg-runtime.pgpass", f"*:5432:knowledgeos:knowledgeos_runtime:{pg_runtime_pass}\n")

write_secret(
    "admin-pg.env",
    f"KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL=postgresql://postgres:{pg_admin_pass}@{pg_primary}:5432/knowledgeos?sslmode=require\n",
)
write_secret(
    "runtime-pg.env",
    f"KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL=postgresql://knowledgeos_runtime:{pg_runtime_pass}@{pg_primary}:5432/knowledgeos?sslmode=require\n",
)
write_secret(
    "runtime-pg-wrong-host.env",
    f"KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL=postgresql://knowledgeos_runtime:{pg_runtime_pass}@{pg_wrong_san}:5432/knowledgeos?sslmode=require\n",
)
write_secret(
    "runtime-pg-restored.env",
    f"KNOWLEDGEOS_ACCOUNTS_POSTGRES_URL=postgresql://knowledgeos_runtime:{pg_runtime_pass}@{pg_restored}:5432/knowledgeos?sslmode=require\n",
)
write_secret(
    "create-runtime-role.sql",
    f"CREATE ROLE knowledgeos_runtime WITH LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD '{pg_runtime_pass}';\n",
)
write_secret(
    "grant-runtime-role.sql",
    """GRANT CONNECT ON DATABASE knowledgeos TO knowledgeos_runtime;
GRANT USAGE ON SCHEMA knowledgeos_auth TO knowledgeos_runtime;
GRANT SELECT, INSERT, UPDATE ON TABLE
  knowledgeos_auth.users,
  knowledgeos_auth.invitations,
  knowledgeos_auth.web_sessions,
  knowledgeos_auth.api_tokens
TO knowledgeos_runtime;
GRANT SELECT, INSERT ON TABLE knowledgeos_auth.audit_events TO knowledgeos_runtime;
DO $$
BEGIN
  EXECUTE format(
    'GRANT USAGE, SELECT ON SEQUENCE %s TO knowledgeos_runtime',
    pg_get_serial_sequence('knowledgeos_auth.audit_events', 'seq')
  );
END
$$;
""",
)
write_secret(
    "login.json",
    json.dumps({"id": "drilladmin", "password": app_admin_pass}),
)
PY

cat > "$work_dir/vault/team/notes/welcome.md" <<'MD'
# 복구 검증 기준 노트
KnowledgeOS 0.2.0-rc3-k3s 백업 및 복원 무결성 검증용 합성 문서입니다.
MD

start_pg_container() {
  local name="$1"
  shift
  docker run -d --name "$name" --network "$net_name" "$@" \
    -e POSTGRES_DB=knowledgeos \
    -e POSTGRES_USER=postgres \
    -v "$work_dir/secrets/pg_admin_pass:/run/secrets/pg_admin_pass:ro" \
    -v "$work_dir/secrets/pg-admin.pgpass:/run/secrets/pg-admin.pgpass:ro" \
    -v "$work_dir/secrets/pg-runtime.pgpass:/run/secrets/pg-runtime.pgpass:ro" \
    -v "$work_dir/tls/ca.crt:/run/tls/ca.crt:ro" \
    -v "$work_dir/tls/server.crt:/run/tls/server.crt:ro" \
    -v "$work_dir/tls/server.key:/run/tls/server.key:ro" \
    "$pg_image" \
    sh -c '
      set -eu
      install -m 0600 -o postgres -g postgres /run/secrets/pg_admin_pass /tmp/pg_admin_pass
      install -m 0644 -o postgres -g postgres /run/tls/ca.crt /tmp/ca.crt
      install -m 0644 -o postgres -g postgres /run/tls/server.crt /tmp/pg.crt
      install -m 0600 -o postgres -g postgres /run/tls/server.key /tmp/pg.key
      install -m 0600 -o root -g root /run/secrets/pg-admin.pgpass /root/.pgpass.admin
      install -m 0600 -o root -g root /run/secrets/pg-runtime.pgpass /root/.pgpass.runtime
      cat > /docker-entrypoint-initdb.d/01-require-tls.sh <<'"'"'EOS'"'"'
#!/bin/sh
set -eu
sed -i "s/^host all all all.*/hostssl all all all scram-sha-256/" "$PGDATA/pg_hba.conf"
EOS
      chmod 0755 /docker-entrypoint-initdb.d/01-require-tls.sh
      export POSTGRES_PASSWORD_FILE=/tmp/pg_admin_pass
      exec docker-entrypoint.sh postgres \
        -c ssl=on \
        -c ssl_cert_file=/tmp/pg.crt \
        -c ssl_key_file=/tmp/pg.key
    ' >/dev/null

  for _ in $(seq 1 30); do
    if docker exec "$name" pg_isready -h 127.0.0.1 -U postgres -d knowledgeos >/dev/null 2>&1; then
      break
    fi
    sleep 1
  done
  docker exec "$name" pg_isready -h 127.0.0.1 -U postgres -d knowledgeos >/dev/null
}

psql_admin() {
  local container="$1"
  shift
  docker exec -i "$container" \
    env PGPASSFILE=/root/.pgpass.admin PGSSLMODE=verify-full PGSSLROOTCERT=/tmp/ca.crt \
    psql -v ON_ERROR_STOP=1 -h "$container" -U postgres -d knowledgeos "$@"
}

psql_runtime() {
  local container="$1"
  shift
  docker exec -i "$container" \
    env PGPASSFILE=/root/.pgpass.runtime PGSSLMODE=verify-full PGSSLROOTCERT=/tmp/ca.crt \
    psql -v ON_ERROR_STOP=1 -h "$container" -U knowledgeos_runtime -d knowledgeos "$@"
}

verify_runtime_least_privilege() {
  local container="$1"
  local flags
  flags=$(psql_runtime "$container" -tAc \
    "SELECT rolsuper || ',' || rolcreatedb || ',' || rolcreaterole FROM pg_roles WHERE rolname = 'knowledgeos_runtime';")
  [[ "$flags" == "false,false,false" ]]

  if psql_runtime "$container" -c "DELETE FROM knowledgeos_auth.audit_events;" >/dev/null 2>&1; then
    echo "FAIL: knowledgeos_runtime unexpectedly permitted DELETE on audit_events" >&2
    exit 1
  fi
  if psql_runtime "$container" -c "CREATE TABLE knowledgeos_auth.forbidden_probe (id int);" >/dev/null 2>&1; then
    echo "FAIL: knowledgeos_runtime unexpectedly permitted CREATE TABLE in knowledgeos_auth" >&2
    exit 1
  fi
}

echo "[1/8] Starting isolated network and TLS-enforced PostgreSQL 18.7 (${pg_image})..."
docker network create "$net_name" >/dev/null
start_pg_container "$pg_primary" --network-alias "$pg_wrong_san"

echo "[2/8] Applying v2 auth schema as admin (postgres), separating least-privilege knowledgeos_runtime role, and bootstrapping drill admin..."
psql_admin "$pg_primary" < "$repo_root/backend/schemas/web-accounts.sql" >/dev/null
psql_admin "$pg_primary" < "$work_dir/secrets/create-runtime-role.sql" >/dev/null
psql_admin "$pg_primary" < "$work_dir/secrets/grant-runtime-role.sql" >/dev/null
verify_runtime_least_privilege "$pg_primary"

# Bootstrap drill admin via hosted admin connection over sslmode=verify-full + CA, password on stdin only.
docker run --rm -i --user "${host_uid}:${host_gid}" --network "$net_name" \
  --env-file "$work_dir/secrets/admin-pg.env" \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE=/etc/knowledgeos/postgres-ca/ca.crt \
  -v "$work_dir/tls/ca.crt:/etc/knowledgeos/postgres-ca/ca.crt:ro" \
  "$backend_image" \
  set-web-account --admin drilladmin editor "" < "$work_dir/secrets/app_admin_pass" >/dev/null

echo "[3/8] Verifying TLS verify-full negative cases (wrong CA and wrong SAN hostname must be rejected)..."
set +e
timeout 15 docker run --rm --user "${host_uid}:${host_gid}" --network "$net_name" \
  --env-file "$work_dir/secrets/runtime-pg.env" \
  -e KNOWLEDGEOS_BIND_ADDRESS=127.0.0.1:0 \
  -e KNOWLEDGEOS_KNOWLEDGE_ROOT=/data/knowledge \
  -e KNOWLEDGEOS_STATE_ROOT=/data/state \
  -e KNOWLEDGEOS_TRUSTED_ORIGIN=https://drill.knowledgeos.local \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE=/etc/knowledgeos/postgres-ca/ca.crt \
  -v "$work_dir/tls/wrong-ca.crt:/etc/knowledgeos/postgres-ca/ca.crt:ro" \
  -v "$work_dir/vault:/data/knowledge" \
  -v "$work_dir/state:/data/state" \
  "$backend_image" >"$work_dir/tls-wrong-ca.log" 2>&1
wrong_ca_rc=$?

timeout 15 docker run --rm --user "${host_uid}:${host_gid}" --network "$net_name" \
  --env-file "$work_dir/secrets/runtime-pg-wrong-host.env" \
  -e KNOWLEDGEOS_BIND_ADDRESS=127.0.0.1:0 \
  -e KNOWLEDGEOS_KNOWLEDGE_ROOT=/data/knowledge \
  -e KNOWLEDGEOS_STATE_ROOT=/data/state \
  -e KNOWLEDGEOS_TRUSTED_ORIGIN=https://drill.knowledgeos.local \
  -e KNOWLEDGEOS_ACCOUNTS_POSTGRES_CA_FILE=/etc/knowledgeos/postgres-ca/ca.crt \
  -v "$work_dir/tls/ca.crt:/etc/knowledgeos/postgres-ca/ca.crt:ro" \
  -v "$work_dir/vault:/data/knowledge" \
  -v "$work_dir/state:/data/state" \
  "$backend_image" >"$work_dir/tls-wrong-host.log" 2>&1
wrong_host_rc=$?
set -e

if [[ "$wrong_ca_rc" -eq 0 || "$wrong_ca_rc" -eq 124 ]]; then
  echo "FAIL: backend accepted untrusted CA (rc=${wrong_ca_rc})" >&2
  exit 1
fi
if [[ "$wrong_host_rc" -eq 0 || "$wrong_host_rc" -eq 124 ]]; then
  echo "FAIL: backend accepted SAN hostname mismatch (rc=${wrong_host_rc})" >&2
  exit 1
fi

wrong_ca_reason=$(grep -E 'error performing TLS handshake.*(self-signed certificate|unable to get local issuer|unknown issuer)' "$work_dir/tls-wrong-ca.log" | head -n1 || true)
if [[ -z "$wrong_ca_reason" ]]; then
  echo "FAIL: wrong CA rejection log did not contain distinct issuer/CA verification failure:" >&2
  cat "$work_dir/tls-wrong-ca.log" >&2
  exit 1
fi
if grep -Eiq 'Hostname mismatch|IP address mismatch' "$work_dir/tls-wrong-ca.log"; then
  echo "FAIL: wrong CA log unexpectedly reported hostname/IP mismatch" >&2
  exit 1
fi

wrong_host_reason=$(grep -Ei 'error performing TLS handshake.*(Hostname mismatch|IP address mismatch|not valid for|does not match)' "$work_dir/tls-wrong-host.log" | head -n1 || true)
if [[ -z "$wrong_host_reason" ]]; then
  echo "FAIL: wrong SAN hostname rejection log did not contain distinct hostname mismatch failure:" >&2
  cat "$work_dir/tls-wrong-host.log" >&2
  exit 1
fi
echo "  TLS negative check 1 PASS (wrong CA, rc=${wrong_ca_rc}): ${wrong_ca_reason}"
echo "  TLS negative check 2 PASS (wrong SAN, rc=${wrong_host_rc}): ${wrong_host_reason}"

echo "[4/8] Starting RC backend (strictly as least-privilege knowledgeos_runtime + verify-full TLS) and frontend containers..."
docker run -d --name "$be_primary" --user "${host_uid}:${host_gid}" --network "$net_name" --network-alias backend \
  --env-file "$work_dir/secrets/runtime-pg.env" \
  -e KNOWLEDGEOS_BIND_ADDRESS=0.0.0.0:3000 \
  -e KNOWLEDGEOS_KNOWLEDGE_ROOT=/data/knowledge \
  -e KNOWLEDGEOS_STATE_ROOT=/data/state \
  -e KNOWLEDGEOS_TRUSTED_ORIGIN=https://drill.knowledgeos.local \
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

echo "[5/8] Verifying /healthz, /api/health, /api/ready, /api/web/auth-config, /mcp (3 rounds)..."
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

echo "[6/8] Creating Korean note via hosted session & testing outage detection..."
login_headers="$work_dir/secrets/login_headers.txt"
login_code=$(curl --silent --dump-header "$login_headers" --output /dev/null --write-out '%{http_code}' \
  -X POST "${base_url}/api/web/session" \
  -H 'Content-Type: application/json' \
  -H 'Origin: https://drill.knowledgeos.local' \
  -H 'X-Forwarded-Proto: https' \
  --data-binary @"$work_dir/secrets/login.json")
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

# Failure 1: Vault read-only (0500) -> /api/health 200, /api/ready 503
chmod 0500 "$work_dir/vault"
ro_health=$(curl --silent --output /dev/null --write-out '%{http_code}' "${base_url}/api/health")
ro_ready=$(curl --silent --output "$work_dir/ro_ready.json" --write-out '%{http_code}' "${base_url}/api/ready")
[[ "$ro_health" == "200" && "$ro_ready" == "503" ]]
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["checks"]["vault"]=="failed", d' "$work_dir/ro_ready.json"
chmod 0700 "$work_dir/vault"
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

echo "[7/8] Running consistent backup (Vault + admin pg_dump over verify-full TLS, excluding derived index)..."
docker stop "$be_primary" >/dev/null
tar -C "$work_dir/vault" -cf "$work_dir/backup/vault.tar" .
docker exec "$pg_primary" \
  env PGPASSFILE=/root/.pgpass.admin PGSSLMODE=verify-full PGSSLROOTCERT=/tmp/ca.crt \
  pg_dump -h "$pg_primary" -U postgres -d knowledgeos > "$work_dir/backup/knowledgeos.sql"

echo "[8/8] Restoring into brand-new clean PG 18.7 (separated admin/runtime roles) + clean Vault/State and verifying..."
tar -C "$work_dir/restored-vault" -xf "$work_dir/backup/vault.tar"
restored_sha=$(sha256sum "$work_dir/restored-vault/team/notes/백업검증.md" | awk '{print $1}')
[[ "$orig_sha" == "$restored_sha" ]]

start_pg_container "$pg_restored"
psql_admin "$pg_restored" < "$work_dir/secrets/create-runtime-role.sql" >/dev/null
psql_admin "$pg_restored" < "$work_dir/backup/knowledgeos.sql" >/dev/null
psql_admin "$pg_restored" < "$work_dir/secrets/grant-runtime-role.sql" >/dev/null
verify_runtime_least_privilege "$pg_restored"

docker run -d --name "$be_restored" --user "${host_uid}:${host_gid}" --network "$net_name" \
  -p 127.0.0.1::3000 \
  --env-file "$work_dir/secrets/runtime-pg-restored.env" \
  -e KNOWLEDGEOS_BIND_ADDRESS=0.0.0.0:3000 \
  -e KNOWLEDGEOS_KNOWLEDGE_ROOT=/data/knowledge \
  -e KNOWLEDGEOS_STATE_ROOT=/data/state \
  -e KNOWLEDGEOS_TRUSTED_ORIGIN=https://drill.knowledgeos.local \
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

restored_headers="$work_dir/secrets/restored_headers.txt"
r_login=$(curl --silent --dump-header "$restored_headers" --output /dev/null --write-out '%{http_code}' \
  -X POST "${restored_url}/api/web/session" \
  -H 'Content-Type: application/json' \
  -H 'Origin: https://drill.knowledgeos.local' \
  -H 'X-Forwarded-Proto: https' \
  --data-binary @"$work_dir/secrets/login.json")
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

echo "ALL CHECKS PASSED: RC images (${backend_image}, ${frontend_image}) verified with verify-full TLS (incl. wrong CA & SAN rejection), separated admin/runtime DB roles, outage drills, backup/restore SHA-256 (${restored_sha}), and search index regeneration."
