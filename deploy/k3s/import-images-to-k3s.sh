#!/usr/bin/env bash
set -Eeuo pipefail

if (( EUID != 0 )); then
  echo 'Run this script with sudo so k3s ctr can import the reviewed local images.' >&2
  exit 1
fi

declare -A EXPECTED_IDS=(
  ["localhost/pinkpg/knowledgeos-backend:0.1.0-k3s"]="sha256:ff86dd06b8ae37b113ce70ac133ecb99662b3ad0e71415649175f54e0ed74ed8"
  ["localhost/pinkpg/knowledgeos-frontend:0.1.0-k3s"]="sha256:9ab1cb5e77a925cc1bba2ff4fc7199b6138de1e464582035a6ab1e046425e7c3"
)

images=(
  "localhost/pinkpg/knowledgeos-backend:0.1.0-k3s"
  "localhost/pinkpg/knowledgeos-frontend:0.1.0-k3s"
)

for image in "${images[@]}"; do
  actual_id=$(docker image inspect "$image" --format '{{.Id}}')
  if [[ "$actual_id" != "${EXPECTED_IDS[$image]}" ]]; then
    printf 'Image ID mismatch for %s (expected %s, got %s). Rebuild or update EXPECTED_IDS after review.\n' \
      "$image" "${EXPECTED_IDS[$image]}" "$actual_id" >&2
    exit 1
  fi
done

archive=$(mktemp /tmp/knowledgeos-k3s-images.XXXXXX.tar)
trap 'rm -f "$archive"' EXIT

docker save -o "$archive" "${images[@]}"
/usr/local/bin/k3s ctr images import "$archive"

for image in "${images[@]}"; do
  /usr/local/bin/k3s ctr images list -q | grep -Fx "$image" >/dev/null || {
    printf 'Imported image tag not found in k3s containerd: %s\n' "$image" >&2
    exit 1
  }
  printf 'Verified image imported into k3s containerd: %s\n' "$image"
done
