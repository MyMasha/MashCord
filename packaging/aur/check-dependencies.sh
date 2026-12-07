#!/usr/bin/env bash
# Compare exact dependency entries, including duplicate names and ABI floors.
set -euo pipefail
archive=""
if [[ $# -ge 1 ]]; then
  if [[ "$1" = /* ]]; then
    archive=$1
  else
    archive="$PWD/$1"
  fi
fi
cd -- "$(dirname -- "$0")"
source ./PKGBUILD
if [[ -z "$archive" ]]; then
  archive=${source_x86_64[0]##*/}
fi
test -f "$archive"
comparison_dir=$(mktemp -d)
trap 'rm -rf -- "$comparison_dir"' EXIT HUP INT TERM
printf '%s\n' "${depends[@]}" | LC_ALL=C sort > "$comparison_dir/recipe"
bsdtar -xOf "$archive" .PKGINFO > "$comparison_dir/pkginfo"
sed -n 's/^depend = //p' "$comparison_dir/pkginfo" | LC_ALL=C sort > "$comparison_dir/release"
test -s "$comparison_dir/release"
diff -u "$comparison_dir/release" "$comparison_dir/recipe"
