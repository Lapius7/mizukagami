#!/bin/bash
# 窓の取り込みと、プロセス単位の音の取り込みを確かめる(約 25 秒)。結果は target/app/cap/ に置く。
root="$(cd "$(dirname "$0")/.." && pwd)"; d="$("$root/scripts/win.sh" dir)"
"$root/scripts/idle.sh" || exit 75
/bin/cp -f "$root/target/media/mark.h265" "$root/crates/core/tests/data/mix-eld-480.lp" "$d/"
/bin/rm -rf "$d/app-cap"; mkdir -p "$d/app-cap"; printf "pin=false\nstats=true\n$SET" > "$d/app-cap/settings.txt"
(KEEP=1 EXTRA="--speaker --hush" "$root/scripts/app.sh" cap 24 "$ACT" -- 1 --video mark.h265 --audio mix-eld-480.lp --marks app-cap/sent.txt --seconds 21) &
cd "$d"; sleep 4
./probe.exe window --class MizukagamiTest --seconds 7 --out app-cap/open $PROBE </dev/null
(./probe.exe sound --class MizukagamiTest --seconds 6 --out app-cap/loop.f32 </dev/null) &
./probe.exe window --class MizukagamiTest --seconds 6 --out app-cap/hidden --cover </dev/null
wait
