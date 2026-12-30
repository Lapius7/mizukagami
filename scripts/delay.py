"""送った時刻と取り込んだ時刻の差。引数: sent.txt open.marks"""
import sys
sent = {}
for l in open(sys.argv[1]):
    n, t = l.split(); sent.setdefault(int(n), []).append(float(t))
d, seen, last = [], set(), None
miss = 0
for l in open(sys.argv[2]):
    n, t = l.split(); n, t = int(n), float(t)
    c = [x for x in sent.get(n, []) if x <= t]
    if not c: continue
    if last is not None and n != last:
        miss += max(0, (n - last) % 480 - 1)
    if n != last: d.append(t - max(c))
    last = n
d.sort()
q = lambda p: d[int(len(d) * p)]
print(f"{sys.argv[2]}: new frames {len(d)} skipped {miss}  send->capture p50 {q(.5):.1f} p95 {q(.95):.1f} max {d[-1]:.1f} ms")
