#!/bin/bash
# 配布用の実行ファイルを作り、dist/ に置く。
set -e
cd "$(dirname "$0")/.."
. <(grep -E '^BRAND_ID=' brand.env)
cargo build --release --target x86_64-pc-windows-gnu -p receiver-app
mkdir -p dist
/bin/cp -f target/x86_64-pc-windows-gnu/release/receiver.exe "dist/$BRAND_ID.exe"
ls -l "dist/$BRAND_ID.exe"
