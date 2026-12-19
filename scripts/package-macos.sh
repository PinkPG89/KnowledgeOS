#!/bin/sh
set -eu

if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then
    printf '%s\n' 'Run on an Apple Silicon Mac.' >&2
    exit 1
fi

repo=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
app_src="$repo/apps/desktop"
target_dir=${CARGO_TARGET_DIR:-"$app_src/target"}
cargo=${CARGO:-cargo}
target=aarch64-apple-darwin

package_id=$("$cargo" pkgid --locked --manifest-path "$app_src/Cargo.toml")
version=${package_id##*@}
"$cargo" build --locked --release --manifest-path "$app_src/Cargo.toml" \
    --target "$target" --target-dir "$target_dir"

mkdir -p "$target_dir/macos"
package_dir=$(mktemp -d "$target_dir/macos/KnowledgeOS.XXXXXX")
app="$package_dir/KnowledgeOS.app"
mkdir -p "$app/Contents/MacOS"
install -m 755 "$target_dir/$target/release/knowledgeos-desktop" "$app/Contents/MacOS/knowledgeos-desktop"
plist="$app/Contents/Info.plist"
cp "$app_src/Info.plist" "$plist"
plutil -insert CFBundleShortVersionString -string "$version" "$plist"
plutil -insert CFBundleVersion -string "$version" "$plist"
plutil -lint -s "$plist"
codesign --sign - --timestamp=none "$app"
codesign --verify --strict "$app"

printf '%s\n' "$app"
