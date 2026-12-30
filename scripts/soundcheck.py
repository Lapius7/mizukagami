"""鳴らすはずだった音と、参照の復号結果を比べる。引数: 出力.f32 参照48k.f32"""
import sys, numpy as np
a = np.fromfile(sys.argv[1], np.float32).reshape(-1, 2); r = np.fromfile(sys.argv[2], np.float32).reshape(-1, 2)
print("captured %.1f s, reference %.1f s, peak %.3f / %.3f, nan %d" % (len(a) / 48000, len(r) / 48000, abs(a).max(), abs(r).max(), np.isnan(a).sum()))
n = 9600
q = []
for s in range(int(len(a) * .2), len(a) - n, max(n, len(a) // 12)):
    x = a[s:s + n]
    if abs(x).max() < 1e-3: continue
    # 音量の大きい所に引かれないよう、区間ごとの大きさで割る
    f = sum(np.fft.rfft(r[:, ch], len(r) + n) * np.conj(np.fft.rfft(x[:, ch], len(r) + n)) for ch in (0, 1))
    e = np.cumsum(np.concatenate([[0], (r.astype(np.float64) ** 2).sum(1)]))
    c = np.fft.irfft(f)[:len(r) - n] / np.sqrt(e[n:len(r)] - e[:len(r) - n] + 1e-9); k = int(c.argmax()); y = r[k:k + n]
    q.append([round(float(np.corrcoef(x[:, ch], y[:, ch])[0, 1]), 4) for ch in (0, 1)] + [round(float(abs(x).max() / abs(y).max()), 3)])
print("correlation L, R, level:", *q)
