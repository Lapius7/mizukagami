#!/bin/sh
# HLSL を変えたときだけ実行する。Windows SDK の fxc で変換し、結果もリポジトリに入れる。
set -e
cd "$(dirname "$0")/../crates/app/shaders"
FXC="${FXC:-$(ls -d "/mnt/c/Program Files (x86)/Windows Kits/10/bin/"10.*/x64/fxc.exe | tail -1)}"
"$FXC" /nologo /O3 /T vs_5_0 /E vs /Fo vs.cso video.hlsl
"$FXC" /nologo /O3 /T ps_5_0 /E ps /Fo ps.cso video.hlsl
"$FXC" /nologo /O3 /T ps_5_0 /E psFlat /Fo flat.cso video.hlsl
"$FXC" /nologo /O3 /T ps_5_0 /E psBlur /Fo blur.cso video.hlsl
"$FXC" /nologo /O3 /T ps_5_0 /E psSoft /Fo soft.cso video.hlsl
"$FXC" /nologo /O3 /T ps_5_0 /E psImage /Fo image.cso video.hlsl
"$FXC" /nologo /O3 /T ps_5_0 /E psShade /Fo shade.cso video.hlsl
