#!/bin/bash
# 計測に使う映像を target/media に作る。引数: 名前 幅 高さ コーデック Mbps [秒]
set -e
cd "$(dirname "$0")/.."; mkdir -p target/media; cd target/media
name=$1 w=$2 h=$3 codec=$4 mbps=$5 sec=${6:-5}
src="testsrc2=s=${w}x${h}:r=60:d=$sec,noise=alls=8:allf=t"
# 下端に、コマの番号を 16 桁の白黒で描く。取り込みまでの遅れを測るときに読む
if [ -n "$MARK" ]; then
  src="testsrc2=s=${w}x${h}:r=60:d=$sec,drawbox=x=0:y=ih*15/16:w=iw:h=ih/16:color=black:t=fill"
  for i in $(seq 0 15); do src="$src,drawbox=x=iw*$i/16:y=ih*15/16:w=iw/16:h=ih/16:color=white:t=fill:enable='mod(floor(n/$((1 << i)))\\,2)'"; done
fi
common=(-pix_fmt yuv420p -bf 0 -g 600 -color_range pc -colorspace bt709 -color_primaries bt709 -color_trc bt709)
if [ "$codec" = h264 ]; then
  enc=(-c:v libx264 -preset ultrafast -tune zerolatency -b:v ${mbps}M -maxrate ${mbps}M -bufsize ${mbps}M)
else
  enc=(-c:v libx265 -preset ultrafast -b:v ${mbps}M -x265-params log-level=none:bframes=0:repeat-headers=1:keyint=600:scenecut=0)
fi
ffmpeg -nostdin -v error -y -f lavfi -i "$src" "${common[@]}" "${enc[@]}" "$name.$codec" </dev/null
