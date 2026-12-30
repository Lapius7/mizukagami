#!/usr/bin/env python3
"""THIRD_PARTY_NOTICES を作り直す。使う crate を変えたら動かす: python3 -I scripts/notices.py"""
import json, os, re, subprocess
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
tree = subprocess.run(["cargo", "tree", "--target", "x86_64-pc-windows-gnu", "-p", "receiver-app", "-e", "normal", "--prefix", "none", "--format", "{p}"], cwd=root, capture_output=True, text=True, check=True).stdout
used = {tuple(l.split()[:2]) for l in tree.splitlines() if l and "/crates/" not in l}
meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-gnu"], cwd=root, capture_output=True, text=True, check=True).stdout)
texts, rows = {}, []
for p in sorted(meta["packages"], key=lambda p: p["name"]):
    if (p["name"], "v" + p["version"]) not in used:
        continue
    d = os.path.dirname(p["manifest_path"])
    # 選べるときは MIT を選ぶ
    names = [f for f in sorted(os.listdir(d)) if re.match(r"(?i)(license|licence|copying|unlicense)", f) and os.path.isfile(os.path.join(d, f))]
    mit = [f for f in names if "mit" in f.lower()]
    lic = p["license"] or ""
    pick = mit or [f for f in names if "apache" not in f.lower()] or names
    pick += [f for f in names if "unicode" in f.lower() and f not in pick]
    rows.append(f'  {p["name"]} {p["version"]}  ({lic})  {p["repository"] or ""}'.rstrip())
    assert pick, p["name"]
    for f in pick:
        t = open(os.path.join(d, f), encoding="utf-8", errors="replace").read().replace("\r", "").strip()
        k = re.sub(r"\s+", " ", t)
        texts.setdefault(k, (t, []))[1].append(f'{p["name"]} {p["version"]}')
line = "=" * 78
out = [open(os.path.join(root, "scripts", "notices-head.txt"), encoding="utf-8").read().rstrip(), "", line, "Rust crates", line, "", *rows, ""]
for t, who in texts.values():
    out += [line, ", ".join(who), line, "", t, ""]
open(os.path.join(root, "THIRD_PARTY_NOTICES"), "w", encoding="utf-8").write("\n".join(out))
print(len(rows), "crates,", len(texts), "texts")
