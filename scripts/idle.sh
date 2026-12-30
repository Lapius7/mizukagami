#!/bin/bash
# Windows でゲームが動いていたら 1 を返す。試験を始める前に必ず見る。
list=$(cd /mnt/c && /mnt/c/Windows/System32/tasklist.exe /FO CSV /NH </dev/null 2>/dev/null | tr -d '\r') || { echo "タスクの一覧を取れないので、試験をしない" >&2; exit 1; }
# 試験の許しが出ているときだけ、動いたままの物を判定から外す(例: IDLE_SKIP=javaw)
[ -z "$IDLE_SKIP" ] || list=$(grep -viE "^\"($IDLE_SKIP)\." <<<"$list")
[ -n "$list" ] || { echo "タスクの一覧が空なので、試験をしない" >&2; exit 1; }
hit=$(grep -iE '^"(VALORANT|cs2|csgo|Fortnite|r5apex|RobloxPlayer|osu!|League of Legends|TslGame|Overwatch|GenshinImpact|StarRail|ZenlessZoneZero|Minecraft|javaw|RainbowSix|destiny2|eldenring|GTA5|RocketLeague|Palworld|bf[0-9]+\.|cod\.|FiveM|deadlock|MarvelRivals|[^"]*-Win64-Shipping)[^"]*"' <<<"$list" | head -1 | cut -d, -f1)
[ -z "$hit" ] || { echo "ゲーム中なので試験をしない: $hit" >&2; exit 1; }
