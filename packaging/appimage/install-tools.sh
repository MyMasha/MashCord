#!/bin/sh
# Build tools only; downloads are pinned by both version and SHA-256.
set -eu
test "$(uname -s)-$(uname -m)" = Linux-x86_64
mkdir -p target/appimage-tools
cd target/appimage-tools
tmp=$(mktemp -d ./staging.XXXXXX)
trap 'rm -rf -- "$tmp"' EXIT HUP INT TERM

fetch() {
  url=$1
  sha256=$2
  target=$3
  mode=$4
  file="$tmp/$target"
  curl --proto '=https' --proto-redir '=https' --tlsv1.2 --fail --location --retry 3 \
    --output "$file" -- "$url"
  printf '%s  %s\n' "$sha256" "$file" | sha256sum --check
  chmod -- "$mode" "$file"
  mv -f -- "$file" "$target"
}

fetch \
  https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
  ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 \
  appimagetool 755
fetch \
  https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
  2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d \
  runtime-x86_64 644
