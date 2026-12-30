#!/bin/bash
# 引数: 受信側の追加引数 -- 送信側の引数。受信側の記録を表示する。
d="$("$(dirname "$0")/win.sh" dir)"; cd "$d"
r=(); while [ "$1" != "--" ]; do r+=("$1"); shift; done; shift
timeout 60 ./receiver.exe --log r.log "${r[@]}" </dev/null & sleep 1.5
timeout 50 ./test-sender.exe --port 7123 "$@" </dev/null; wait; /bin/cat r.log
