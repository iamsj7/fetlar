# /// script
# requires-python = ">=3.11"
# ///
"""Markdown tables for RESULTS.md from out/bench.json and out/report.json.

    uv run tools/writer-check/tables.py
"""
import json
from pathlib import Path

OUT = Path(__file__).resolve().parent / "out"
bench = json.loads((OUT / "bench.json").read_text())
meta, results = bench["meta"], bench["results"]
FETLAR_NAMES = {"fetlar", "fetlar (shared strings)"}

print(f"Machine: {meta['machine']}, {meta['os']}, {meta['date']}, median of {meta['runs']} runs\n")
for kind in ("xlsx", "docx", "csv"):
    rows = [r for r in results if r["kind"] == kind]
    if not rows:
        continue
    n = rows[0]["rows"]
    unit = {"xlsx": "rows x 6 columns", "docx": "paragraphs", "csv": "rows x 6 columns"}[kind]
    print(f"### {kind} ({n:,} {unit})\n")
    print("| Writer | Language | Version | Seconds | Peak MB | File MB | Readable | Note |")
    print("|---|---|---|---:|---:|---:|---|---|")
    ok = sorted((r for r in rows if r.get("seconds") is not None), key=lambda r: r["seconds"])
    for r in ok + [r for r in rows if r.get("seconds") is None]:
        if r.get("seconds") is None:
            print(f"| {r['writer']} | {r['language']} | {r['version']} | - | - | - | no | {r.get('error', '')} |")
        else:
            print(f"| {r['writer']} | {r['language']} | {r['version']} | {r['seconds']:.2f} | {r['peak_mb']:.0f} | {r['size_mb']:.1f} | yes | {r.get('note', '')} |")
    print()

report = json.loads((OUT / "report.json").read_text())
by: dict[tuple[str, str], list] = {}
for r in report:
    by.setdefault((r["kind"], r["adapter"]), []).append(r)
print("### Accuracy without Office (package, Open XML SDK validator, Fetlar read-back, feature asserts)\n")
print("| Kind | Writer | Cases | Passed | Unsupported | Failed | Failed because |")
print("|---|---|---:|---:|---:|---:|---|")
for (kind, ad), rs in sorted(by.items()):
    passed = sum(r["status"] == "pass" for r in rs)
    uns = sum(r["status"] == "unsupported" or bool(r.get("unsupported")) for r in rs if r["status"] != "pass")
    failed = len(rs) - passed - uns
    why: dict[str, int] = {}
    for r in rs:
        if r["status"] == "pass" or r["status"] == "unsupported" or r.get("unsupported"):
            continue
        s = r["status"].removeprefix("FAIL: ")
        for part in ("schema", "package", "content", "features") if s.startswith("FAIL") is False else ():
            if part in s:
                why[part] = why.get(part, 0) + 1
    print(f"| {kind} | {ad} | {len(rs)} | {passed} | {uns} | {failed} | {', '.join(f'{k} x{v}' for k, v in why.items())} |")
