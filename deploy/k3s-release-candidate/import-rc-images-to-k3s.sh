#!/usr/bin/env bash
set -Eeuo pipefail

# Approval-gated script: imports ONLY the new release candidate tags (0.2.0-rc3-k3s)
# into k3s containerd while strictly preserving existing 0.1.0-k3s, 0.2.0-rc1-k3s, and 0.2.0-rc2-k3s tags.
if (( EUID != 0 )); then
  echo 'Run this script with sudo AFTER explicit approval to import reviewed 0.2.0-rc3-k3s images into k3s containerd.' >&2
  exit 1
fi

BACKEND_IMAGE="localhost/pinkpg/knowledgeos-backend:0.2.0-rc3-k3s"
FRONTEND_IMAGE="localhost/pinkpg/knowledgeos-frontend:0.2.0-rc3-k3s"

# Update EXPECTED_IDS with the exact reviewed Docker image IDs before execution.
EXPECTED_BACKEND_ID="${KNOWLEDGEOS_RC_BACKEND_ID:-}"
EXPECTED_FRONTEND_ID="${KNOWLEDGEOS_RC_FRONTEND_ID:-}"

if [[ -z "$EXPECTED_BACKEND_ID" || -z "$EXPECTED_FRONTEND_ID" ]]; then
  echo 'Set KNOWLEDGEOS_RC_BACKEND_ID and KNOWLEDGEOS_RC_FRONTEND_ID to the reviewed Docker image IDs before importing.' >&2
  exit 1
fi

declare -A EXPECTED_IDS=(
  ["$BACKEND_IMAGE"]="$EXPECTED_BACKEND_ID"
  ["$FRONTEND_IMAGE"]="$EXPECTED_FRONTEND_ID"
)

images=("$BACKEND_IMAGE" "$FRONTEND_IMAGE")

for image in "${images[@]}"; do
  actual_id=$(docker image inspect "$image" --format '{{.Id}}')
  if [[ "$actual_id" != "${EXPECTED_IDS[$image]}" ]]; then
    printf 'Image ID mismatch for %s (expected %s, got %s).\n' \
      "$image" "${EXPECTED_IDS[$image]}" "$actual_id" >&2
    exit 1
  fi
done

archive=$(mktemp /tmp/knowledgeos-k3s-rc-images.XXXXXX.tar)
trap 'rm -f "$archive"' EXIT

docker save -o "$archive" "${images[@]}"
/usr/local/bin/k3s ctr images import "$archive"

for image in "${images[@]}"; do
  /usr/local/bin/k3s ctr images list -q | grep -Fx "$image" >/dev/null || {
    printf 'Imported RC image tag not found in k3s containerd: %s\n' "$image" >&2
    exit 1
  }
  printf 'Verified RC image imported into k3s containerd (0.1.0-k3s untouched): %s\n' "$image"
done
