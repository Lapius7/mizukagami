#!/bin/bash
# 版がそろっているかを確かめる。タグを渡すと、タグとも比べる: scripts/version.sh v0.0.6
set -e
cd "$(dirname "$0")/.."
want=$(sed -n 's/^BRAND_VERSION=//p' brand.env | tr -d '\r')
bad=0
same() { [ "$2" = "$want" ] || { echo "$1 の版が brand.env と違う: ${2:-なし} / $want" >&2; bad=1; }; }
[[ "$want" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "brand.env の版が読めない: $want" >&2; exit 1; }
same Cargo.toml "$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
for d in crates/*/; do
  name=$(sed -n 's/^name = "\(.*\)"/\1/p' "$d/Cargo.toml" | head -1)
  same "Cargo.lock($name)" "$(grep -A1 "^name = \"$name\"\$" Cargo.lock | sed -n 's/^version = "\(.*\)"/\1/p')"
done
[ -z "$1" ] || same "タグ $1" "${1#v}"
[ "$bad" = 0 ] || exit 1
echo "$want"
