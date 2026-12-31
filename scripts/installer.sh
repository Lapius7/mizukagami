#!/bin/bash
# インストーラーを作る(実行はしない)。先に scripts/dist.sh で dist/ に exe を置く。
set -e
cd "$(dirname "$0")/.."
scripts/idle.sh || exit 75
. <(sed -E 's/=(.*)/="\1"/' brand.env)
# Inno Setup の場所。ISCC で指定するか、いつもの置き場所から探す
local="$(cd /mnt/c && /mnt/c/Windows/System32/cmd.exe /d /c 'echo %LOCALAPPDATA%' 2>/dev/null </dev/null | tr -d '\r')"
iscc="$ISCC"
for d in "$(wslpath "$local")/Programs" "/mnt/c/Program Files (x86)" "/mnt/c/Program Files"; do
  [ -n "$iscc" ] || { [ -f "$d/Inno Setup 6/ISCC.exe" ] && iscc="$d/Inno Setup 6/ISCC.exe"; } || true
done
[ -n "$iscc" ] || { echo "Inno Setup 6 が見つからない。ISCC に ISCC.exe の場所を渡す" >&2; exit 1; }
"$iscc" /Q "/DName=$BRAND_NAME" "/DId=$BRAND_ID" "/DGuid=$BRAND_GUID" "/DPublisher=$BRAND_PUBLISHER" "/DVersion=$BRAND_VERSION" "$(wslpath -w installer/mizukagami.iss)" </dev/null
ls -l "installer/Output/$BRAND_ID-installer-v$BRAND_VERSION.exe"
