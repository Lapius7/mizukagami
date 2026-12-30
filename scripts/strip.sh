#!/bin/bash
# 切断と復帰などの間を続けて取り込み、連続写真にする。
# 使い方: strip.sh <作業名> <取り込みを始める秒> <取り込む秒> <間隔 ms> <全体の秒> <操作> -- <待つ秒> <送信側の引数> ...
root="$(cd "$(dirname "$0")/.." && pwd)"; d="$("$root/scripts/win.sh" dir)"
name=$1 from=$2 secs=$3 every=$4 all=$5 act=$6; shift 6
/bin/rm -rf "$d/app-$name"; mkdir -p "$d/app-$name"; printf "pin=false\n$SET" > "$d/app-$name/settings.txt"
(KEEP=1 "$root/scripts/app.sh" "$name" "$all" "$act" "$@") &
sleep "$from"; cd "$d"
./probe.exe strip --class "${CLASS:-MizukagamiTest}" --seconds "$secs" --every "$every" --out "app-$name/strip" </dev/null
wait
o="$root/target/app/$name"; n=$(($(stat -c %s "$d/app-$name/strip.raw") / 230400))
ffmpeg -nostdin -v error -y -f rawvideo -pix_fmt bgr24 -s 320x240 -i "$d/app-$name/strip.raw" -frames:v 1 -vf "tile=${COLS:-8}x$(((n + ${COLS:-8} - 1) / ${COLS:-8})):padding=2" "$o/strip.png" </dev/null
grep -v rtsp "$o/log.txt" | cut -c1-200 | grep -v "stats #\|frame interval\|shape\|config\|connected\|asking\|gpu"
