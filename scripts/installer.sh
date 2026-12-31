#!/bin/bash
# インストーラーを作る(実行はしない)。先に scripts/dist.sh で dist/ に exe を置く。
# WSL と、Windows の Git Bash(GitHub Actions)で動く。
set -e
cd "$(dirname "$0")/.."
. <(sed -E 's/\r$//; s/=(.*)/="\1"/' brand.env)
iscc="$ISCC"
if command -v cygpath >/dev/null; then
  # /Q や /D をファイルの場所と間違えて書き換えないようにする
  export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*'
  win() { cygpath -w "$1"; }
  places=("$(cygpath -u "$LOCALAPPDATA")/Programs" "/c/Program Files (x86)" "/c/Program Files")
else
  scripts/idle.sh || exit 75
  win() { wslpath -w "$1"; }
  local="$(cd /mnt/c && /mnt/c/Windows/System32/cmd.exe /d /c 'echo %LOCALAPPDATA%' 2>/dev/null </dev/null | tr -d '\r')"
  places=("$(wslpath "$local")/Programs" "/mnt/c/Program Files (x86)" "/mnt/c/Program Files")
fi
# Inno Setup の場所。ISCC で指定するか、いつもの置き場所から探す
for d in "${places[@]}"; do
  [ -n "$iscc" ] || { [ -f "$d/Inno Setup 6/ISCC.exe" ] && iscc="$d/Inno Setup 6/ISCC.exe"; } || true
done
[ -n "$iscc" ] || { echo "Inno Setup 6 が見つからない。ISCC に ISCC.exe の場所を渡す" >&2; exit 1; }
"$iscc" /Q "/DName=$BRAND_NAME" "/DId=$BRAND_ID" "/DGuid=$BRAND_GUID" "/DPublisher=$BRAND_PUBLISHER" "/DVersion=$BRAND_VERSION" "$(win installer/mizukagami.iss)" </dev/null
ls -l "installer/Output/$BRAND_ID-installer-v$BRAND_VERSION.exe"
