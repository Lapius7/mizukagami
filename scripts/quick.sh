#!/bin/bash
# 手元の確認用に Windows 向けの実行ファイルを作り、一時フォルダへ置く。
cd "$(dirname "$0")/.."
timeout 115 cargo build --profile quick --target x86_64-pc-windows-gnu -p test-sender -p receiver-app -p probe 2>&1 | grep -E "^error|Finished" -A9
scripts/win.sh put
