#!/bin/bash
# MP4 の中身が、元の映像と 1 フレームも違わないことを ffmpeg で確かめる。
cd "$(dirname "$0")/.."; mkdir -p target/check
MP4_OUT=$PWD/target/check timeout 100 cargo test -q -p receiver-core --lib mp4 2>&1 | grep "test result"
sum() { ffmpeg -nostdin -v error -i "$1" -f framemd5 - </dev/null | grep -v "^#" | awk '{print $NF}' > "target/check/$2.md5"; }
sum crates/sender/tests/t180.h264 one; cat target/check/one.md5{,,} > target/check/src.md5
n() { wc -l < target/check/$1.md5; }
for f in full cut skip; do sum target/check/$f.mp4 $f; done
cmp target/check/full.md5 target/check/src.md5 && echo "full: $(n full) フレーム、全部一致"
cmp target/check/cut.md5 <(head -n "$(n cut)" target/check/src.md5) && echo "cut: 途中で切れても先頭の $(n cut) フレームが一致"
cmp target/check/skip.md5 <(tail -n "$(n skip)" target/check/src.md5) && echo "skip: 指定より後の $(n skip) フレームだけが再生される"
