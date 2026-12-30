#!/bin/bash
# アプリ本体を画面の外で動かし、模した送信側をつなぐ。
# 使い方: app.sh <作業名> <秒> <操作の並び> -- <待つ秒> <送信側の引数> [-- <待つ秒> <送信側の引数> ...]
# 記録と PNG は target/app/<作業名>/ に写す。音は出さず、127.0.0.1 だけで待つ。
root="$(cd "$(dirname "$0")/.." && pwd)"
d="$("$root/scripts/win.sh" dir)"; cd "$d" || exit 1
"$root/scripts/idle.sh" || exit 75
name=$1 secs=$2 act=$3; shift 3
port=$((7200 + RANDOM % 600))
[ -n "$KEEP" ] || rm -rf "$d/app-$name"
mkdir -p "$d/app-$name"
timeout $((${secs%.*} + 20)) ./receiver.exe --test-port $port --dir "app-$name" $EXTRA --seconds "$secs" --do "$act" ${GPU:+--gpu "$GPU"} </dev/null &
while [ "$1" = "--" ]; do
  shift; w=$1; shift; a=()
  while [ $# -gt 0 ] && [ "$1" != "--" ]; do a+=("$1"); shift; done
  (sleep "$w"; timeout $((${secs%.*} + 10)) ./test-sender.exe --port $port --pin-file "app-$name/pin.txt" "${a[@]}" </dev/null) &
done
wait
mkdir -p "$root/target/app/$name"; /bin/cp -f "app-$name"/* "$root/target/app/$name/"
