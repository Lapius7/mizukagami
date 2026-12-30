#!/bin/bash
# インストーラーを作る(実行はしない)。先に scripts/dist.sh で dist/ に exe を置く。
set -e
cd "$(dirname "$0")/.."
scripts/idle.sh || exit 75
. <(sed -E 's/=(.*)/="\1"/' brand.env)
iscc="/mnt/c/Users/lap7/AppData/Local/Programs/Inno Setup 6/ISCC.exe"
"$iscc" /Q "/DName=$BRAND_NAME" "/DId=$BRAND_ID" "/DGuid=$BRAND_GUID" "/DPublisher=$BRAND_PUBLISHER" "/DVersion=$BRAND_VERSION" "$(wslpath -w installer/mizukagami.iss)" </dev/null
ls -l "installer/Output/$BRAND_ID-installer-v$BRAND_VERSION.exe"
