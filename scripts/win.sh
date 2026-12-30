#!/bin/bash
# WSL から、窓を画面に出さずに受信側と模した送信側を動かす。実行に要る物だけを Windows の一時フォルダに置く。
# 使い方: win.sh put | win.sh run <exe> <引数...>(出力は端末へ)
set -e
root="$(cd "$(dirname "$0")/.." && pwd)"
win="$(cd /mnt/c && /mnt/c/Windows/System32/cmd.exe /d /c 'echo %LOCALAPPDATA%' 2>/dev/null </dev/null | tr -d '\r')"
case $win in ?:*) ;; *) echo "Windows の一時フォルダが分からない" >&2; exit 1 ;; esac
tmp="$(wslpath "$win")/Temp/mizukagami-dev"
prof=${PROFILE:-quick}
bin="$root/target/x86_64-pc-windows-gnu/$prof"
case $1 in
  put) mkdir -p "$tmp"; for e in receiver test-sender probe; do [ -f "$bin/$e.exe" ] && /bin/cp -f "$bin/$e.exe" "$tmp/"; done
       shift; for f in "$@"; do /bin/cp -f "$f" "$tmp/"; done ;;
  dir) echo "$tmp" ;;
  run) shift; "$root/scripts/idle.sh" || exit 75; cd "$tmp"; e=$1; shift; "./$e" "$@" </dev/null ;;
esac
