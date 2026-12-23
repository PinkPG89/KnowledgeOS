#!/usr/bin/env bash
set -Eeuo pipefail

namespace="apps"
secret_name="knowledgeos-web-accounts"
key_dir="${KNOWLEDGEOS_REHEARSAL_KEY_DIR:-${HOME}/.local/state/knowledgeos-rehearsal}"
rotate=false

if [[ "${1:-}" == "--rotate" ]]; then
  rotate=true
elif [[ -n "${1:-}" ]]; then
  echo "Usage: $0 [--rotate]" >&2
  exit 2
fi

if kubectl -n "$namespace" get secret "$secret_name" >/dev/null 2>&1 && [[ "$rotate" == "false" ]]; then
  printf 'Secret %s/%s already exists; preserving existing rehearsal credentials (use --rotate to replace).\n' \
    "$namespace" "$secret_name"
  exit 0
fi

umask 077
mkdir -p "$key_dir"
chmod 700 "$key_dir"

tmp_dir=$(mktemp -d)
trap 'rm -rf "$tmp_dir"' EXIT

python3 - "$key_dir" "$tmp_dir/accounts.json" <<'PY'
from hashlib import sha256
import json
from pathlib import Path
import secrets
import sys

key_dir = Path(sys.argv[1])
out_path = Path(sys.argv[2])

accounts = []
for role, root in (("reader", "team/notes"), ("editor", "")):
    key = secrets.token_hex(32)
    key_file = key_dir / f"{role}.key"
    key_file.write_text(key, encoding="ascii")
    key_file.chmod(0o600)
    accounts.append({
        "id": role,
        "role": role,
        "root": root,
        "login_token_sha256": sha256(key.encode("ascii")).hexdigest(),
    })

out_path.write_text(json.dumps(accounts), encoding="utf-8")
out_path.chmod(0o600)
PY

kubectl -n "$namespace" create secret generic "$secret_name" \
  --from-file=accounts.json="$tmp_dir/accounts.json" \
  --dry-run=client -o yaml | kubectl apply -f - >/dev/null

printf 'Applied Secret %s/%s (rehearsal keys stored with mode 0600 under %s).\n' \
  "$namespace" "$secret_name" "$key_dir"
