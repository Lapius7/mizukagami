// 映像 1 枚を描く。NV12 / P010 を RGB に直し、回転・切り抜き・角丸をまとめて行う。
cbuffer Layer : register(b0) {
    float4 rect;      // クリップ座標の左・上・右・下
    float4 mapU;      // 表示位置 → 元の絵の横位置
    float4 mapV;
    float4 rowR;      // YUV → RGB
    float4 rowG;
    float4 rowB;
    float4 shape;     // 表示の幅・高さ(画素)、角の半径、不透明度
    float4 size;      // テクスチャの幅・高さ(輝度の画素)、見える幅・高さ
    float4 edge;      // 縁の色と太さ
    float4 mode;      // x: P3 → BT.709 の変換、y: ぼかした背景、z: 速い拡大縮小
    float4 tone;      // 明るさ、コントラスト、彩度、色温度
    float4 more;      // x: 鮮鋭さ
};
// 復号器の出力は配列のテクスチャなので、1 枚だけを見る配列として読む
Texture2DArray<float> luma : register(t0);
Texture2DArray<float2> chroma : register(t1);
SamplerState linearClamp : register(s0);

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

V vs(uint id : SV_VertexID) {
    V o;
    float2 c = float2(id & 1, id >> 1);
    o.pos = float4(lerp(rect.x, rect.z, c.x), lerp(rect.y, rect.w, c.y), 0, 1);
    o.uv = c;
    return o;
}

float2 clampPx(float2 p) { return clamp(p, 0.5, size.zw - 0.5); }
float Y(float2 p) { return luma.SampleLevel(linearClamp, float3(clampPx(p) / size.xy, 0), 0); }

// Catmull-Rom。拡大で輪郭をぼかさない
float cubic(float2 p) {
    float2 c = floor(p - 0.5) + 0.5, f = p - c;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2, o12 = w2 / w12;
    float2 a = c - 1.0, b = c + o12, d = c + 2.0;
    float s = Y(float2(b.x, a.y)) * w12.x * w0.y + Y(float2(a.x, b.y)) * w0.x * w12.y + Y(float2(b.x, b.y)) * w12.x * w12.y
            + Y(float2(d.x, b.y)) * w3.x * w12.y + Y(float2(b.x, d.y)) * w12.x * w3.y;
    float t = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return s / t;
}

float3 toRgb(float y, float2 c) {
    float4 v = float4(y, c, 1);
    return float3(dot(rowR, v), dot(rowG, v), dot(rowB, v));
}

float cover(float2 uv, float r) {
    float2 h = shape.xy * 0.5, q = abs(uv * shape.xy - h) - h + r;
    float d = length(max(q, 0)) + min(max(q.x, q.y), 0) - r;
    return d;
}

float4 ps(V i) : SV_Target {
    float2 p = float2(dot(mapU.xyz, float3(i.uv, 1)), dot(mapV.xyz, float3(i.uv, 1))) * size.zw;
    float2 dx = ddx(p), dy = ddy(p);
    float sx = length(dx), sy = length(dy), s = max(sx, sy);
    float y; float2 c;
    // 色差は輝度の左の列に揃っている
    float2 cp = p + float2(0.5, 0);
    if (mode.z > 0) {
        y = Y(p);
        c = chroma.SampleLevel(linearClamp, float3(clamp(cp, 1, size.zw - 1) / size.xy, 0), 0);
    } else if (s > 1.05) {
        int n = min((int)ceil(s), 8);
        y = 0; c = 0;
        [loop] for (int a = 0; a < n; a++) [loop] for (int b = 0; b < n; b++) {
            float2 o = ((a + 0.5) / n - 0.5) * dx + ((b + 0.5) / n - 0.5) * dy;
            y += Y(p + o);
        }
        y /= n * n;
        [loop] for (int k = 0; k < 4; k++) {
            float2 o = ((k & 1) * 0.5 - 0.25) * dx + ((k >> 1) * 0.5 - 0.25) * dy;
            c += chroma.SampleLevel(linearClamp, float3(clamp(cp + o, 1, size.zw - 1) / size.xy, 0), 0);
        }
        c /= 4;
    } else {
        y = s < 0.98 ? cubic(p) : Y(p);
        c = chroma.SampleLevel(linearClamp, float3(clamp(cp, 1, size.zw - 1) / size.xy, 0), 0);
    }
    if (more.x > 0) {
        // 周りとの差を強める。表示の 1 画素に合わせて見るので、縮小しても効き方が変わらない
        float2 u = dx * max(1, 1 / max(sx, 1e-3)), v = dy * max(1, 1 / max(sy, 1e-3));
        float m = (Y(p + u) + Y(p - u) + Y(p + v) + Y(p - v)) * 0.25;
        y = y + clamp((y - m) * more.x * 2.0, -0.12, 0.12);
    }
    float3 rgb = saturate(toRgb(y, c));
    if (mode.x > 0) {
        float3 l = pow(rgb, 2.2);
        l = float3(dot(l, float3(1.2249, -0.2247, 0)), dot(l, float3(-0.0420, 1.0419, 0)), dot(l, float3(-0.0196, -0.0786, 1.0979)));
        rgb = pow(saturate(l), 1 / 2.2);
    }
    if (any(tone != 0)) {
        rgb = pow(rgb, exp2(-tone.x * 1.2));
        rgb = saturate((rgb - 0.5) * (tone.y > 0 ? 1 + tone.y * 1.2 : 1 + tone.y * 0.8) + 0.5);
        rgb *= float3(1 + tone.w * 0.18, 1 + tone.w * 0.02, 1 - tone.w * 0.18);
        float g = dot(rgb, float3(0.2126, 0.7152, 0.0722));
        rgb = saturate(lerp(g.xxx, rgb, tone.z > 0 ? 1 + tone.z * 1.2 : 1 + tone.z));
    }
    float a = shape.w;
    if (shape.z > 0 || edge.w > 0) {
        float d = cover(i.uv, shape.z);
        a *= saturate(0.5 - d);
        if (edge.w > 0) rgb = lerp(rgb, edge.rgb, saturate(d + edge.w + 0.5));
    }
    return float4(rgb * a, a);
}

// 画面の部品を描いた絵を、映像の上に 1 画素ずつ重ねる。色には不透明度を掛けてある
Texture2D<float4> flat : register(t0);
float4 psFlat(V i) : SV_Target { return flat.Load(int3(i.pos.xy, 0)); }

// 余白に敷く画像。切り抜き方は mapU と mapV で決める
Texture2D<float4> photo : register(t0);
float4 psImage(V i) : SV_Target {
    float2 p = float2(dot(mapU.xyz, float3(i.uv, 1)), dot(mapV.xyz, float3(i.uv, 1)));
    return float4(photo.Sample(linearClamp, p).rgb, 1);
}

// 映像の影。四角を外へ広げて描き、内側は映像に任せる
float4 psShade(V i) : SV_Target {
    float2 inner = shape.xy, all = inner + size.xx * 2;
    float2 h = inner * 0.5, q = abs(i.uv * all - all * 0.5) - h + shape.z;
    float d = length(max(q, 0)) + min(max(q.x, q.y), 0) - shape.z;
    float k = saturate(1 - d / size.x);
    return float4(0, 0, 0, k * k * shape.w);
}

// ぼかした背景。小さく描いた絵を、暗くして引き伸ばす
Texture2D<float4> small : register(t0);
float4 psBlur(V i) : SV_Target {
    float2 t = size.zw / size.xy;
    float3 s = 0; float n = 0;
    [loop] for (int a = -4; a <= 4; a++) {
        float w = exp(-a * a / 8.0);
        s += small.SampleLevel(linearClamp, i.uv + mode.zw * a, 0).rgb * w;
        n += w;
    }
    return float4(s / n * mode.y, 1);
}

// つながりが切れた映像。ぼかしておいた小さな絵を、暗くして元の絵の上に重ねる
float4 psSoft(V i) : SV_Target {
    float a = shape.w;
    if (shape.z > 0) a *= saturate(0.5 - cover(i.uv, shape.z));
    return float4(small.SampleLevel(linearClamp, i.uv, 0).rgb * mode.y * a, a);
}
