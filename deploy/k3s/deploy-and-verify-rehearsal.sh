#!/usr/bin/env bash
set -Eeuo pipefail

script_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
namespace="apps"
mode="check"

case "${1:---check}" in
  --check)
    mode="check"
    ;;
  --execute)
    mode="execute"
    ;;
  --rollback)
    mode="rollback"
    ;;
  *)
    echo "Usage: $0 [--check | --execute | --rollback]" >&2
    exit 2
    ;;
esac

timers=(
  "k3s-observability-monitor.timer"
  "k3s-incident-monitor.timer"
  "k3s-incident-worker.timer"
)

declare -A ORIG_ENABLED=()
declare -A ORIG_ACTIVE=()
timers_paused=false
pf_pid=""

record_timers() {
  for t in "${timers[@]}"; do
    ORIG_ENABLED[$t]=$(systemctl --user is-enabled "$t" 2>/dev/null || true)
    ORIG_ACTIVE[$t]=$(systemctl --user is-active "$t" 2>/dev/null || true)
    printf 'Timer %s: enabled=%s active=%s\n' "$t" "${ORIG_ENABLED[$t]}" "${ORIG_ACTIVE[$t]}"
  done
}

pause_active_timers() {
  timers_paused=true
  for t in "${timers[@]}"; do
    if [[ "${ORIG_ACTIVE[$t]}" == "active" ]]; then
      systemctl --user stop "$t"
      local svc="${t%.timer}.service"
      local waited=0
      while [[ "$(systemctl --user is-active "$svc" 2>/dev/null || true)" == "activating" ]]; do
        if (( waited >= 60 )); then
          printf 'Timeout waiting for oneshot %s to finish; aborting before mutation.\n' "$svc" >&2
          exit 1
        fi
        sleep 1
        waited=$((waited + 1))
      done
    fi
  done
}

restore_timers() {
  if [[ -n "$pf_pid" ]]; then
    kill "$pf_pid" >/dev/null 2>&1 || true
    wait "$pf_pid" >/dev/null 2>&1 || true
    pf_pid=""
  fi
  if [[ "$timers_paused" != "true" ]]; then
    return 0
  fi
  local rc=0
  for t in "${timers[@]}"; do
    if [[ "${ORIG_ACTIVE[$t]}" == "active" ]]; then
      systemctl --user start "$t" || rc=1
    fi
    local cur_enabled cur_active
    cur_enabled=$(systemctl --user is-enabled "$t" 2>/dev/null || true)
    cur_active=$(systemctl --user is-active "$t" 2>/dev/null || true)
    if [[ "$cur_enabled" != "${ORIG_ENABLED[$t]}" || "$cur_active" != "${ORIG_ACTIVE[$t]}" ]]; then
      printf 'Timer restore mismatch for %s (expected enabled=%s active=%s, got enabled=%s active=%s)\n' \
        "$t" "${ORIG_ENABLED[$t]}" "${ORIG_ACTIVE[$t]}" "$cur_enabled" "$cur_active" >&2
      rc=1
    fi
  done
  systemctl --user list-timers --all --no-pager | grep -E 'NEXT|k3s-' || true
  return "$rc"
}

trap restore_timers EXIT

record_timers

if [[ "$mode" == "check" ]]; then
  echo 'Running read-only preflight (timers untouched)...'
  kubectl apply -k "$script_dir" --dry-run=server
  if kubectl -n "$namespace" get secret knowledgeos-web-accounts >/dev/null 2>&1; then
    echo 'Secret apps/knowledgeos-web-accounts: present'
  else
    echo 'Secret apps/knowledgeos-web-accounts: not yet created (will be generated on --execute)'
  fi
  echo 'Preflight check passed.'
  exit 0
fi

pause_active_timers

if [[ "$mode" == "rollback" ]]; then
  echo 'Removing KnowledgeOS rehearsal resources from apps namespace (PVCs preserved unless deleted manually)...'
  kubectl delete -f "$script_dir/frontend.yaml" --ignore-not-found
  kubectl delete -f "$script_dir/backend.yaml" --ignore-not-found
  kubectl delete -f "$script_dir/configmap.yaml" --ignore-not-found
  echo 'Rollback complete. PVCs knowledgeos-rehearsal-{vault,state} and Secret were preserved.'
  exit 0
fi

# --execute
"$script_dir/bootstrap-rehearsal-accounts.sh"
kubectl apply -k "$script_dir"

kubectl -n "$namespace" rollout status deployment/knowledgeos-backend --timeout=120s
kubectl -n "$namespace" rollout status deployment/knowledgeos-frontend --timeout=120s

echo 'Checking Ready endpoints...'
kubectl -n "$namespace" get pods -l app.kubernetes.io/name=knowledgeos -o wide
kubectl -n "$namespace" get endpoints knowledgeos-backend knowledgeos-frontend

local_port=18080
kubectl -n "$namespace" port-forward svc/knowledgeos-frontend "${local_port}:8080" >/dev/null 2>&1 &
pf_pid=$!

ready=false
for _ in $(seq 1 20); do
  if curl --fail --silent --max-time 2 "http://127.0.0.1:${local_port}/healthz" >/dev/null 2>&1; then
    ready=true
    break
  fi
  sleep 1
done
if [[ "$ready" != "true" ]]; then
  echo 'Timed out waiting for port-forward to knowledgeos-frontend.' >&2
  exit 1
fi

echo 'Verifying /healthz, /api/health, and unauthenticated /mcp boundary (3 consecutive rounds)...'
for round in 1 2 3; do
  healthz=$(curl --fail --silent --show-error "http://127.0.0.1:${local_port}/healthz")
  [[ "$healthz" == "ok" ]]

  api_health=$(curl --fail --silent --show-error "http://127.0.0.1:${local_port}/api/health")
  python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["status"]=="ok"' <<<"$api_health"

  mcp_code=$(curl --silent --output /dev/null --write-out '%{http_code}' \
    -X POST "http://127.0.0.1:${local_port}/mcp" \
    -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}')
  [[ "$mcp_code" == "401" ]]

  printf 'Round %d PASS: /healthz=ok, /api/health=ok, unauth /mcp=%s\n' "$round" "$mcp_code"
done

echo 'KnowledgeOS k3s rehearsal deployment and verification PASSED.'
