#!/bin/bash
# 配布用の実行ファイルを dist/ に置く。ビルド済みなら `dist.sh --built` で、その exe を使う。
set -e
cd "$(dirname "$0")/.."
. <(grep -E '^BRAND_ID=' brand.env)
[ "$1" = "--built" ] || cargo build --locked --release --target x86_64-pc-windows-gnu -p receiver-app
mkdir -p dist
/bin/cp -f target/x86_64-pc-windows-gnu/release/receiver.exe "dist/$BRAND_ID.exe"
ls -l "dist/$BRAND_ID.exe"
