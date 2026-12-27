#!/usr/bin/env bash
set -euo pipefail

umask 077

SOURCE_VAULT="${SOURCE_VAULT:-/data/AppData/obsidian}"
TARGET_ROOT="${TARGET_ROOT:-/data/AppData/knowledgeos}"
TARGET_VAULT="${TARGET_VAULT:-${TARGET_ROOT}/vault}"
ACTIVE_IMPORT="${TARGET_VAULT}/imports/obsidian"
TRASH_IMPORT="${TARGET_VAULT}/_trash/obsidian"
ARCHIVE_ROOT="${TARGET_ROOT}/import-archive"
CONFLICT_ROOT="${TARGET_ROOT}/import-conflicts"

usage() {
  cat <<'EOF'
Usage:
  migrate-obsidian-vault.sh --dry-run
  migrate-obsidian-vault.sh --execute [--preserve-target]
  migrate-obsidian-vault.sh --verify
  migrate-obsidian-vault.sh --archive-app-state

Environment overrides:
  SOURCE_VAULT  Source Obsidian Vault
  TARGET_ROOT   KnowledgeOS persistent data root
  TARGET_VAULT  KnowledgeOS active Vault

Safety rules:
  - Never modifies SOURCE_VAULT and never deletes target files.
  - --dry-run compares against the actual target directories when present and reports any modified target conflicts.
  - --execute refuses to overwrite modified target files by default (exit 3).
  - --execute --preserve-target keeps modified target files untouched, saves the differing source copies under
    ${TARGET_ROOT}/import-conflicts/<timestamp>/, and copies only new or identical files into the Vault.
EOF
}

require_source() {
  if [[ ! -d "$SOURCE_VAULT" ]]; then
    printf 'Source Vault does not exist: %s\n' "$SOURCE_VAULT" >&2
    exit 1
  fi
}

ensure_target_layout() {
  mkdir -p \
    "$ACTIVE_IMPORT" \
    "$TRASH_IMPORT" \
    "$TARGET_VAULT/_attachments" \
    "$TARGET_VAULT/_templates" \
    "$TARGET_VAULT/ai" \
    "$TARGET_VAULT/daily" \
    "$TARGET_VAULT/inbox" \
    "$TARGET_VAULT/projects" \
    "$TARGET_VAULT/references"
}

# Detect files that already exist in target with different content from source.
# Prints one "<area>\t<relpath>\t<src_sha256>\t<dst_sha256>" line per conflicting file.
detect_conflicts() {
  python3 - "$SOURCE_VAULT" "$ACTIVE_IMPORT" "$TRASH_IMPORT" <<'PY'
import hashlib, os, sys
from pathlib import Path

source = Path(sys.argv[1])
active_dst = Path(sys.argv[2])
trash_dst = Path(sys.argv[3])

def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()

def scan_pair(area: str, src_root: Path, dst_root: Path, skip_hidden: bool) -> None:
    if not src_root.is_dir() or not dst_root.is_dir():
        return
    for root, dirs, files in os.walk(src_root):
        if skip_hidden:
            dirs[:] = [d for d in dirs if not d.startswith(".")]
            files = [f for f in files if not f.startswith(".")]
        dirs.sort()
        files.sort()
        rel_dir = Path(root).relative_to(src_root)
        for name in files:
            src_file = Path(root) / name
            if src_file.is_symlink() or not src_file.is_file():
                continue
            rel = (rel_dir / name).as_posix()
            dst_file = dst_root / rel
            if dst_file.exists() and dst_file.is_file() and not dst_file.is_symlink():
                src_hash = sha256(src_file)
                dst_hash = sha256(dst_file)
                if src_hash != dst_hash:
                    print(f"{area}\t{rel}\t{src_hash}\t{dst_hash}")

scan_pair("active", source, active_dst, skip_hidden=True)
scan_pair("trash", source / ".trash", trash_dst, skip_hidden=False)
PY
}

preserve_conflicting_sources() {
  local conflicts="$1"
  local timestamp
  local conflict_dir
  timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
  conflict_dir="${CONFLICT_ROOT}/${timestamp}"
  mkdir -p "$conflict_dir"

  while IFS=$'\t' read -r area rel src_hash dst_hash; do
    [[ -z "$area" ]] && continue
    local src_file
    if [[ "$area" == "active" ]]; then
      src_file="${SOURCE_VAULT}/${rel}"
    else
      src_file="${SOURCE_VAULT}/.trash/${rel}"
    fi
    local saved_copy="${conflict_dir}/${area}/${rel}"
    mkdir -p "$(dirname "$saved_copy")"
    cp -p "$src_file" "$saved_copy"
    printf 'Preserved target edit (%s) and saved source copy: %s (source=%s target=%s)\n' \
      "$area/$rel" "$saved_copy" "$src_hash" "$dst_hash"
  done <<<"$conflicts"

  chmod -R go-rwx "$conflict_dir"
  printf 'Conflict source copies saved under: %s\n' "$conflict_dir"
}

sync_active_content() {
  local mode="${1:-execute}"
  local target_dir="${2:-$ACTIVE_IMPORT}"
  local -a rsync_args=(--archive --checksum --ignore-existing --human-readable --itemize-changes)
  if [[ "$mode" == "--dry-run" ]]; then
    rsync_args+=(--dry-run)
  fi

  rsync "${rsync_args[@]}" \
    --exclude='.*' \
    "$SOURCE_VAULT/" \
    "$target_dir/"
}

sync_legacy_trash() {
  if [[ ! -d "$SOURCE_VAULT/.trash" ]]; then
    return
  fi

  local mode="${1:-execute}"
  local target_dir="${2:-$TRASH_IMPORT}"
  local -a rsync_args=(--archive --checksum --ignore-existing --human-readable --itemize-changes)
  if [[ "$mode" == "--dry-run" ]]; then
    rsync_args+=(--dry-run)
  fi

  rsync "${rsync_args[@]}" \
    "$SOURCE_VAULT/.trash/" \
    "$target_dir/"
}

verify_mirror() {
  local active_changes
  local trash_changes=""

  active_changes="$(
    rsync \
      --archive \
      --checksum \
      --delete \
      --dry-run \
      --itemize-changes \
      --exclude='.*' \
      "$SOURCE_VAULT/" \
      "$ACTIVE_IMPORT/"
  )"

  if [[ -d "$SOURCE_VAULT/.trash" ]]; then
    trash_changes="$(
      rsync \
        --archive \
        --checksum \
        --delete \
        --dry-run \
        --itemize-changes \
        "$SOURCE_VAULT/.trash/" \
        "$TRASH_IMPORT/"
    )"
  fi

  if [[ -n "$active_changes" || -n "$trash_changes" ]]; then
    printf '%s\n' 'Migration verification failed; source and target differ.' >&2
    [[ -n "$active_changes" ]] && printf '%s\n' "$active_changes" >&2
    [[ -n "$trash_changes" ]] && printf '%s\n' "$trash_changes" >&2
    exit 1
  fi

  printf '%s\n' 'Migration verification passed.'
}

archive_app_state() {
  local timestamp
  local archive_path

  timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
  archive_path="${ARCHIVE_ROOT}/obsidian-app-state-${timestamp}"
  mkdir -p "$archive_path"

  rsync \
    --archive \
    --include='/.obsidian/***' \
    --include='/.smart-env/***' \
    --include='/.stfolder/***' \
    --include='/.stfolder.removed-*/***' \
    --include='/.DS_Store' \
    --include='/.silverbullet.auth.json' \
    --exclude='*' \
    "$SOURCE_VAULT/" \
    "$archive_path/"

  chmod -R go-rwx "$archive_path"
  printf 'Application state archived outside the active Vault: %s\n' "$archive_path"
}

run_dry_run() {
  local preview_root=""
  local active_target="$ACTIVE_IMPORT"
  local trash_target="$TRASH_IMPORT"

  if [[ ! -d "$active_target" || ! -d "$trash_target" ]]; then
    preview_root="$(mktemp -d)"
    trap '[[ -n "${preview_root:-}" ]] && rm -rf "$preview_root"' EXIT
    if [[ ! -d "$active_target" ]]; then
      active_target="${preview_root}/active"
      mkdir -p "$active_target"
    fi
    if [[ ! -d "$trash_target" ]]; then
      trash_target="${preview_root}/trash"
      mkdir -p "$trash_target"
    fi
  fi

  printf 'Dry-run active content: %s -> %s\n' "$SOURCE_VAULT" "$ACTIVE_IMPORT"
  sync_active_content "--dry-run" "$active_target"
  sync_legacy_trash "--dry-run" "$trash_target"

  local conflicts
  conflicts="$(detect_conflicts)"
  if [[ -n "$conflicts" ]]; then
    printf 'Conflicts detected against existing target edits (would abort --execute unless --preserve-target is passed):\n'
    while IFS=$'\t' read -r area rel src_hash dst_hash; do
      [[ -z "$area" ]] && continue
      printf '  CONFLICT [%s] %s (source=%s target=%s)\n' "$area" "$rel" "$src_hash" "$dst_hash"
    done <<<"$conflicts"
  else
    printf 'No modified target conflicts detected.\n'
  fi
}

run_execute() {
  local preserve_target="false"
  if [[ "${1:-}" == "--preserve-target" ]]; then
    preserve_target="true"
  elif [[ -n "${1:-}" ]]; then
    usage >&2
    exit 2
  fi

  ensure_target_layout

  local conflicts
  conflicts="$(detect_conflicts)"
  if [[ -n "$conflicts" ]]; then
    if [[ "$preserve_target" != "true" ]]; then
      printf 'Migration aborted: existing target files differ from source and will not be overwritten.\n' >&2
      while IFS=$'\t' read -r area rel src_hash dst_hash; do
        [[ -z "$area" ]] && continue
        printf '  CONFLICT [%s] %s (source=%s target=%s)\n' "$area" "$rel" "$src_hash" "$dst_hash" >&2
      done <<<"$conflicts"
      printf 'Re-run with --execute --preserve-target to keep target edits and save differing source copies separately.\n' >&2
      exit 3
    fi
    preserve_conflicting_sources "$conflicts"
  fi

  sync_active_content "execute" "$ACTIVE_IMPORT"
  sync_legacy_trash "execute" "$TRASH_IMPORT"
  printf 'Non-destructive migration completed: %s\n' "$TARGET_VAULT"
}

main() {
  require_source

  case "${1:---dry-run}" in
    --dry-run)
      run_dry_run
      ;;
    --execute)
      shift
      run_execute "${1:-}"
      ;;
    --verify)
      verify_mirror
      ;;
    --archive-app-state)
      archive_app_state
      ;;
    --help|-h)
      usage
      ;;
    *)
      usage >&2
      exit 2
      ;;
  esac
}

main "$@"
